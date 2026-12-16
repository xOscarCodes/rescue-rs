//! Sequential, read-only physical acquisition. Unlike Snapshot, this copies
//! the source bytes verbatim even when the name has an evidence extension.
use crate::{Cancel, ImageSource, invalid};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{File, Metadata, OpenOptions},
    io::{self, ErrorKind},
    path::Path,
};

mod output;
use output::Output;

const CHUNK: usize = 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Options {
    /// Continue only a compatible, incomplete acquisition.
    pub resume: bool,
    /// Unit of isolation and zero filling on a failed read, in bytes.
    pub sector_size: u32,
    /// Explicitly allow zero filling after repeated media I/O errors.
    pub salvage: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            resume: false,
            sector_size: 512,
            salvage: false,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub bytes: u64,
    pub sector_size: u32,
    pub salvage: bool,
    pub failed_sectors: u64,
    /// Hash of image.dd, including any zero-filled sectors.
    pub sha256: String,
    pub map_sha256: String,
}

fn check_cancel(cancel: &Cancel) -> io::Result<()> {
    if cancel.cancelled() {
        Err(io::Error::new(
            ErrorKind::Interrupted,
            "acquisition cancelled",
        ))
    } else {
        Ok(())
    }
}

#[cfg(unix)]
fn block(meta: &Metadata) -> bool {
    use std::os::unix::fs::FileTypeExt;
    meta.file_type().is_block_device()
}

#[cfg(windows)]
fn block(_: &Metadata) -> bool {
    false
}

#[derive(Serialize, PartialEq)]
struct Header {
    version: u32,
    bytes: u64,
    sector_size: u32,
    block_device: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    media_identity: Option<String>,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(unix)]
    rdev: u64,
    #[cfg(unix)]
    modified: (i64, i64),
    #[cfg(windows)]
    created: u64,
    #[cfg(windows)]
    modified: u64,
}

impl Header {
    fn read(mut file: &File, sector_size: u32) -> io::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        #[cfg(windows)]
        use std::os::windows::fs::MetadataExt;
        let meta = file.metadata()?;
        let bytes = if meta.is_file() {
            meta.len()
        } else if block(&meta) {
            use std::io::{Seek, SeekFrom};
            // Block nodes often report st_size == 0. No probing beyond EOF,
            // platform-specific ioctl or scan for other devices.
            let size = file.seek(SeekFrom::End(0))?;
            if !size.is_multiple_of(sector_size as u64) {
                return Err(invalid(
                    "block device length is not a multiple of the sector size",
                ));
            }
            size
        } else {
            return Err(invalid("expected a regular file or Unix block device"));
        };
        if bytes == 0 || bytes > i64::MAX as u64 {
            return Err(invalid("empty source or unknown/unsupported capacity"));
        }
        Ok(Self {
            version: 1,
            bytes,
            sector_size,
            block_device: block(&meta),
            media_identity: None,
            #[cfg(unix)]
            device: meta.dev(),
            #[cfg(unix)]
            inode: meta.ino(),
            #[cfg(unix)]
            rdev: meta.rdev(),
            #[cfg(unix)]
            modified: (meta.mtime(), meta.mtime_nsec()),
            #[cfg(windows)]
            created: meta.creation_time(),
            #[cfg(windows)]
            modified: meta.last_write_time(),
        })
    }
}

/// Copy one explicitly named source into a private directory. Progress counts
/// bytes checked against an existing prefix as well as newly written bytes.
/// A cancelled run returns Interrupted and never publishes a success report.
/// See docs/acquire.md for the stable-source and trusted-directory assumptions.
pub fn acquire(
    source: &Path,
    destination: &Path,
    options: &Options,
    cancel: &Cancel,
    progress: impl FnMut(u64, u64),
) -> io::Result<Report> {
    check_cancel(cancel)?;
    let size = options.sector_size;
    if !size.is_power_of_two() || !(512..=65536).contains(&size) {
        return Err(invalid(
            "sector size must be a power of two from 512 to 65536 bytes",
        ));
    }
    let meta = output::checked_metadata(source)?;
    // Reject pipes before open, which could otherwise block indefinitely.
    if !meta.is_file() && !block(&meta) {
        return Err(invalid("expected a regular file or Unix block device"));
    }
    let mut open = OpenOptions::new();
    open.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        open.share_mode(1); // FILE_SHARE_READ only. Deny writes through aliases.
    }
    let input = open.open(source)?;
    let header = Header::read(&input, size)?;
    let check = || {
        if Header::read(&input, size)? != header {
            return Err(io::Error::other("source changed during acquisition"));
        }
        Ok(())
    };
    capture(
        &input,
        &header,
        destination,
        options,
        cancel,
        progress,
        check,
    )
}

/// Acquire a whole device chosen with [crate::devices::list]. The caller
/// must explicitly choose an offline source and a separate destination.
/// Recheck the OS identity and geometry before starting and after reading.
pub fn acquire_disk(
    device: &crate::devices::Device,
    destination: &Path,
    resume: bool,
    salvage: bool,
    cancel: &Cancel,
    progress: impl FnMut(u64, u64),
) -> io::Result<Report> {
    check_cancel(cancel)?;
    device.recheck(cancel)?;
    // On Linux Output::open checks the open source's device number for
    // both the direct block path and whole-disk acquisition commands.
    #[cfg(not(target_os = "linux"))]
    device.check_destination(output::container(destination, resume))?;
    let mut open = OpenOptions::new();
    open.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Physical drives require FILE_SHARE_READ | FILE_SHARE_WRITE even
        // for read-only handles. No write access is requested.
        open.share_mode(3);
    }
    #[cfg(unix)]
    if !block(&output::checked_metadata(&device.path)?) {
        return Err(invalid("expected an OS block device"));
    }
    let input = open.open(&device.path)?;
    let identity = || -> io::Result<Header> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        #[cfg(unix)]
        let meta = input.metadata()?;
        #[cfg(unix)]
        if !block(&meta) || meta.rdev() != output::checked_metadata(&device.path)?.rdev() {
            return Err(invalid("device node changed"));
        }
        #[cfg(target_os = "linux")]
        {
            use std::io::{Seek, SeekFrom};
            if (&input).seek(SeekFrom::End(0))? != device.size {
                return Err(invalid("device capacity changed"));
            }
        }
        Ok(Header {
            version: 2,
            bytes: device.size,
            sector_size: device.sector_size,
            block_device: true,
            media_identity: Some(device.identity.clone()),
            #[cfg(unix)]
            device: meta.dev(),
            #[cfg(unix)]
            inode: meta.ino(),
            #[cfg(unix)]
            rdev: meta.rdev(),
            #[cfg(unix)]
            modified: (meta.mtime(), meta.mtime_nsec()),
            #[cfg(windows)]
            created: 0,
            #[cfg(windows)]
            modified: 0,
        })
    };
    let header = identity()?;
    let check = || {
        device.recheck(cancel)?;
        if identity()? != header {
            return Err(invalid("device changed during acquisition"));
        }
        Ok(())
    };
    check()?;
    let options = Options {
        sector_size: device.sector_size,
        resume,
        salvage,
    };
    capture(
        &input,
        &header,
        destination,
        &options,
        cancel,
        progress,
        check,
    )
}

fn capture(
    source: &dyn ImageSource,
    header: &Header,
    destination: &Path,
    options: &Options,
    cancel: &Cancel,
    mut progress: impl FnMut(u64, u64),
    check_source: impl Fn() -> io::Result<()>,
) -> io::Result<Report> {
    let mut output = Output::open(destination, header, options.resume)?;
    let prefix = output.prefix;
    // Physical handles can impose stricter alignment than an ordinary file,
    // especially on Windows. Align the first read to the largest supported
    // sector size. Subsequent retries start on logical-sector boundaries.
    const ALIGN: usize = 65536;
    let mut storage = vec![0u8; CHUNK + ALIGN - 1];
    let start = storage.as_ptr().align_offset(ALIGN);
    let buffer = &mut storage[start..start + CHUNK];
    let mut map = Vec::new();
    let mut image_hash = Sha256::new();
    let mut map_hash = Sha256::new();
    let mut failed_sectors = 0;
    let mut offset = 0;
    // Recreate both streams from the source. No lengths, offsets or paths
    // from the destination are deserialized or used to skip source data.
    let result = (|| {
        while offset < header.bytes {
            check_cancel(cancel)?;
            if options.resume && offset == prefix {
                check_source()?;
                output.begin_append(cancel)?;
            }
            let n = (header.bytes - offset).min(CHUNK as u64) as usize;
            let chunk = &mut buffer[..n];
            map.clear();
            failed_sectors += read_block(source, offset, chunk, &mut map, options, cancel)
                .map_err(|e| {
                    io::Error::new(e.kind(), format!("read at byte {offset} failed ({e})"))
                })?;
            check_cancel(cancel)?;
            if offset < prefix {
                output.compare(chunk, &map)?;
            } else {
                output.append(chunk, &map)?;
            }
            image_hash.update(&*chunk);
            map_hash.update(&map);
            offset += n as u64;
            progress(offset, header.bytes);
        }
        Ok::<_, io::Error>(())
    })();
    output.sync()?;
    result?;
    check_cancel(cancel)?;
    let report = Report {
        bytes: offset,
        sector_size: options.sector_size,
        salvage: options.salvage,
        failed_sectors,
        sha256: format!("{:x}", image_hash.finalize()),
        map_sha256: format!("{:x}", map_hash.finalize()),
    };
    output.verify(&report, buffer, cancel)?;
    check_source()?;
    check_cancel(cancel)?;
    output.finish(&report)?;
    Ok(report)
}

// Only read errors associated with media are candidates for substitution.
// EOF, bad alignment, permission errors and cancellation are always fatal.
fn media_error(error: &io::Error) -> bool {
    #[cfg(unix)]
    return error.raw_os_error() == Some(5); // EIO
    #[cfg(windows)]
    return matches!(error.raw_os_error(), Some(23 | 27 | 30 | 1117));
}

fn read_exact_at(
    input: &dyn ImageSource,
    mut offset: u64,
    mut dst: &mut [u8],
    cancel: &Cancel,
) -> io::Result<()> {
    let mut interrupts = 0;
    while !dst.is_empty() {
        check_cancel(cancel)?;
        match input.read_chunk(offset, dst) {
            Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(n) if n > dst.len() => return Err(invalid("invalid read count")),
            Ok(n) => {
                offset += n as u64;
                dst = &mut dst[n..];
            }
            Err(e) if e.kind() == ErrorKind::Interrupted && interrupts < 16 => interrupts += 1,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn read_block(
    input: &dyn ImageSource,
    offset: u64,
    dst: &mut [u8],
    map: &mut Vec<u8>,
    options: &Options,
    cancel: &Cancel,
) -> io::Result<u64> {
    use std::io::Write;
    match read_exact_at(input, offset, dst, cancel) {
        Ok(()) => return Ok(0),
        Err(e) if options.salvage && media_error(&e) => (),
        Err(e) => return Err(e),
    }
    let sector_size = options.sector_size as usize;
    let mut failures = 0;
    'sectors: for (index, sector) in dst.chunks_mut(sector_size).enumerate() {
        let start = offset + (index * sector_size) as u64;
        for _ in 0..3 {
            match read_exact_at(input, start, sector, cancel) {
                Ok(()) => continue 'sectors,
                Err(e) if media_error(&e) => (),
                Err(e) => return Err(e),
            }
        }
        check_cancel(cancel)?;
        sector.fill(0);
        failures += 1;
        writeln!(map, r#"{{"offset":{start},"bytes":{}}}"#, sector.len())?;
    }
    Ok(failures)
}

#[cfg(test)]
mod tests;
