//! All writable names are fixed here. A private parent directory is required:
//! path checks cannot defend against concurrent directory replacement.
use super::{CHUNK, Header, Report, check_cancel};
use crate::{Cancel, invalid};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
};

const HEADER: &str = "acquisition.json";
const IMAGE: &str = "image.dd";
const MAP: &str = "bad-sectors.jsonl";
const REPORT: &str = "report.json";

/// A resumed directory may itself be a mount point. In that case its parent
/// cannot tell us which device would receive the writes.
pub(super) fn container(dir: &Path, resume: bool) -> &Path {
    if resume {
        dir
    } else {
        dir.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
    }
}

pub(super) fn checked_metadata(path: &Path) -> io::Result<Metadata> {
    // Check components separately, including a final link followed by '/'.
    let mut part = PathBuf::new();
    for component in path.components() {
        part.push(component);
        #[cfg(windows)]
        if matches!(component, std::path::Component::Prefix(_)) {
            continue;
        }
        let meta = part.symlink_metadata()?;
        #[cfg(unix)]
        let link = meta.is_symlink();
        #[cfg(windows)]
        let link = {
            use std::os::windows::fs::MetadataExt;
            meta.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
        };
        if link {
            return Err(invalid("use a direct acquisition path without links"));
        }
    }
    part.symlink_metadata()
}

fn regular(path: &Path, _header: &Header) -> io::Result<Metadata> {
    let meta = checked_metadata(path)?;
    if !meta.is_file() {
        return Err(invalid("expected a regular acquisition file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 || (meta.dev(), meta.ino()) == (_header.device, _header.inode) {
            return Err(invalid(
                "acquisition file has another name or aliases the source",
            ));
        }
    }
    Ok(meta)
}

fn open(path: &Path, header: &Header, resume: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    if !resume {
        return options.write(true).create_new(true).open(path);
    }
    regular(path, header)?;
    #[cfg(unix)]
    options.append(true);
    #[cfg(windows)]
    options.write(true);
    let mut file = options.open(path)?;
    file.rewind()?;
    Ok(file)
}

fn sync_dir(_dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(_dir)?.sync_all()?;
    Ok(())
}

pub(super) struct Output<'a> {
    dir: &'a Path,
    header: &'a Header,
    // Exclusive advisory lock for the whole run. The header is immutable.
    _guard: File,
    image: File,
    map: File,
    pub(super) prefix: u64,
    compared: Vec<u8>,
}

impl<'a> Output<'a> {
    pub(super) fn open(dir: &'a Path, header: &'a Header, resume: bool) -> io::Result<Self> {
        let container = checked_metadata(container(dir, resume))?;
        if !container.is_dir() {
            return Err(invalid("expected an acquisition directory"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if header.block_device && container.dev() == header.rdev {
                return Err(invalid("output directory is on the source device"));
            }
            #[cfg(target_os = "linux")]
            if header.block_device {
                crate::devices::check_block_destination(header.rdev, container.dev())?;
            }
        }
        if !resume {
            let builder = fs::DirBuilder::new();
            #[cfg(unix)]
            let mut builder = builder;
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(dir)?;
        }
        let mut guard = open(&dir.join(HEADER), header, resume)?;
        guard.try_lock().map_err(io::Error::from)?;
        let expected = serde_json::to_vec_pretty(header)?;
        if resume {
            for entry in dir.read_dir()? {
                match entry?.file_name().to_str() {
                    Some(HEADER | IMAGE | MAP) => (),
                    Some(REPORT) => return Err(invalid("acquisition already completed")),
                    _ => return Err(invalid("unexpected acquisition directory entry")),
                }
            }
            let mut actual = vec![0; expected.len()];
            guard.read_exact(&mut actual)?;
            if actual != expected || guard.metadata()?.len() != expected.len() as u64 {
                return Err(invalid(
                    "source, sector size or acquisition metadata changed",
                ));
            }
        } else {
            guard.write_all(&expected)?;
            guard.sync_all()?;
        }
        let image = open(&dir.join(IMAGE), header, resume)?;
        let map = open(&dir.join(MAP), header, resume)?;
        let prefix = image.metadata()?.len();
        if prefix > header.bytes || (prefix < header.bytes && !prefix.is_multiple_of(CHUNK as u64))
        {
            return Err(invalid("inconsistent or torn acquisition, start a new run"));
        }
        sync_dir(dir)?;
        Ok(Self {
            dir,
            header,
            _guard: guard,
            image,
            map,
            prefix,
            compared: Vec::new(),
        })
    }

    pub(super) fn compare(&mut self, chunk: &[u8], records: &[u8]) -> io::Result<()> {
        for (file, expected) in [(&mut self.image, chunk), (&mut self.map, records)] {
            if self.compared.len() < expected.len() {
                self.compared.resize(expected.len(), 0);
            }
            let saved = &mut self.compared[..expected.len()];
            file.read_exact(saved)?;
            if saved != expected {
                return Err(invalid(
                    "saved bytes or bad-sector map differ from current source",
                ));
            }
        }
        Ok(())
    }

    pub(super) fn begin_append(&mut self, _cancel: &Cancel) -> io::Result<()> {
        if self.map.stream_position()? != regular(&self.dir.join(MAP), self.header)?.len()
            || regular(&self.dir.join(IMAGE), self.header)?.len() != self.prefix
        {
            return Err(invalid(
                "unexpected bad-sector records or changed image length",
            ));
        }
        // Stable std on Windows exposes no hard link count. Break possible
        // aliases by replacing *only* verified prefixes with private copies.
        #[cfg(windows)]
        {
            for (file, name) in [(&mut self.image, IMAGE), (&mut self.map, MAP)] {
                let mut tmp = tempfile::NamedTempFile::new_in(self.dir)?;
                file.rewind()?;
                self.compared.resize(CHUNK, 0);
                let original = file.metadata()?;
                let mut remaining = original.len();
                while remaining > 0 {
                    check_cancel(_cancel)?;
                    let n = remaining.min(CHUNK as u64) as usize;
                    file.read_exact(&mut self.compared[..n])?;
                    tmp.write_all(&self.compared[..n])?;
                    remaining -= n as u64;
                }
                tmp.as_file().sync_all()?;
                use std::os::windows::fs::MetadataExt;
                let target = regular(&self.dir.join(name), self.header)?;
                if target.creation_time() != original.creation_time()
                    || target.len() != original.len()
                {
                    return Err(invalid("acquisition file changed during resume"));
                }
                // Close the old name before MoveFileEx replaces it on Windows.
                *file = tmp.as_file().try_clone()?;
                tmp.persist(self.dir.join(name)).map_err(|e| e.error)?;
            }
        }
        Ok(())
    }

    pub(super) fn append(&mut self, chunk: &[u8], records: &[u8]) -> io::Result<()> {
        self.map.write_all(records)?;
        self.image.write_all(chunk)
    }

    pub(super) fn sync(&self) -> io::Result<()> {
        self.map.sync_all()?;
        self.image.sync_all()
    }

    pub(super) fn verify(
        &mut self,
        report: &Report,
        buffer: &mut [u8],
        cancel: &Cancel,
    ) -> io::Result<()> {
        for (name, size, expected) in [
            (IMAGE, report.bytes, &report.sha256),
            (MAP, self.map.stream_position()?, &report.map_sha256),
        ] {
            let path = self.dir.join(name);
            if regular(&path, self.header)?.len() != size {
                return Err(invalid("acquisition file size changed"));
            }
            let mut input = File::open(path)?;
            let mut remaining = size;
            let mut hash = Sha256::new();
            while remaining > 0 {
                check_cancel(cancel)?;
                let n = remaining.min(buffer.len() as u64) as usize;
                input.read_exact(&mut buffer[..n])?;
                hash.update(&buffer[..n]);
                remaining -= n as u64;
            }
            if &format!("{:x}", hash.finalize()) != expected {
                return Err(invalid(
                    "acquisition readback did not match source or bad-sector map",
                ));
            }
        }
        Ok(())
    }

    pub(super) fn finish(&self, report: &Report) -> io::Result<()> {
        regular(&self.dir.join(HEADER), self.header)?;
        let mut tmp = tempfile::NamedTempFile::new_in(self.dir)?;
        serde_json::to_writer_pretty(&mut tmp, report)?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(self.dir.join(REPORT))
            .map_err(|e| e.error)?;
        sync_dir(self.dir)
    }
}
