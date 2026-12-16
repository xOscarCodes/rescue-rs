use crate::{Cancel, Fragment, fragments::Gap, invalid};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    sync::Arc,
    sync::atomic::{AtomicU64, Ordering},
};
/// Seekable slice of one open read-only file. Positions are relative to this slice.
#[derive(Clone)]
pub struct View<'a> {
    file: &'a dyn ImageSource,
    start: u64,
    len: u64,
    pos: u64,
    cancel: &'a Cancel,
    // Runs use physical offsets relative to start, in logical copy order.
    // Suffixes and clones share the same immutable run list.
    runs: Option<Arc<[Fragment]>>,
    logical_start: u64,
    // Only format probes have a budget. A cloned reader keeps sharing it.
    probe_bytes_left: Option<&'a AtomicU64>,
}
impl<'a> View<'a> {
    pub fn cancelled(&self) -> bool {
        self.cancel.cancelled()
    }
    pub fn new(
        file: &'a dyn ImageSource,
        start: u64,
        len: u64,
        cancel: &'a Cancel,
    ) -> io::Result<Self> {
        if start.checked_add(len).is_none() {
            return Err(invalid("image range overflow"));
        }
        Ok(Self {
            file,
            start,
            len,
            pos: 0,
            cancel,
            runs: None,
            logical_start: 0,
            probe_bytes_left: None,
        })
    }
    pub(crate) fn with_probe_budget(mut self, remaining: &'a AtomicU64) -> Self {
        self.probe_bytes_left = Some(remaining);
        self
    }
    /// Map a logical file onto two runs of this physical slice. Position
    /// zero and the read budget are preserved, including across reader clones.
    pub(crate) fn skipping(&self, header: u64, gap: Gap, limit: u64) -> io::Result<Self> {
        let offset = header
            .checked_add(gap.split)
            .and_then(|end| end.checked_add_signed(gap.skip))
            .filter(|&offset| offset < self.len && gap.split < limit)
            .ok_or_else(|| invalid("invalid fragment mapping"))?;
        // A tail preceding the signature must stop before reaching it again.
        let end = if offset < header { header } else { self.len };
        self.mapped(vec![
            Fragment {
                offset: header,
                size: gap.split,
            },
            Fragment {
                offset,
                size: (end - offset).min(limit - gap.split),
            },
        ])
    }

    /// A run may precede the previous run on disk, but cannot reuse its bytes.
    pub(crate) fn mapped(&self, runs: Vec<Fragment>) -> io::Result<Self> {
        if self.runs.is_some() || !(2..=crate::fragments::MAX_RUNS).contains(&runs.len()) {
            return Err(invalid("invalid fragment mapping"));
        }
        let mut len = 0;
        for (i, run) in runs.iter().enumerate() {
            if run.size == 0
                || run
                    .offset
                    .checked_add(run.size)
                    .is_none_or(|end| end > self.len)
                || (i > 0 && run.offset == runs[i - 1].offset + runs[i - 1].size)
                || runs[..i].iter().any(|prev| {
                    run.offset < prev.offset + prev.size && prev.offset < run.offset + run.size
                })
            {
                return Err(invalid("invalid fragment mapping"));
            }
            len += run.size;
        }
        Ok(Self {
            start: self.start + self.logical_start,
            logical_start: 0,
            runs: Some(runs.into()),
            len,
            pos: 0,
            ..self.clone()
        })
    }
    pub(crate) fn runs(&self) -> &[Fragment] {
        self.runs.as_deref().unwrap_or_default()
    }

    pub(crate) fn absolute_runs(&self) -> Vec<Fragment> {
        self.runs()
            .iter()
            .map(|r| Fragment {
                offset: self.start + r.offset,
                size: r.size,
            })
            .collect()
    }

    /// Read a logical suffix with the same budget, cancellation and source mapping.
    pub fn suffix(&self, offset: u64) -> io::Result<Self> {
        let len = self
            .len
            .checked_sub(offset)
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        Ok(Self {
            logical_start: self.logical_start + offset,
            len,
            pos: 0,
            ..self.clone()
        })
    }
    pub fn len(&self) -> u64 {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn read_at(&self, pos: u64, mut buf: &mut [u8]) -> io::Result<()> {
        if pos > self.len || buf.len() as u64 > self.len - pos {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if self.cancel.cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        if let Some(bytes) = self.probe_bytes_left {
            // Charge a logical read once, even if the OS retries it. Never
            // allow a rejected request to wrap the counter back to u64::MAX.
            charge(bytes, buf.len() as u64)?;
        }
        let mut logical = self.logical_start + pos;
        while !buf.is_empty() {
            if self.cancel.cancelled() {
                return Err(io::Error::other("cancelled"));
            }
            let mut get = buf.len().min(256 * 1024);
            let mut off = self.start + logical;
            if let Some(runs) = &self.runs {
                let mut within = logical;
                for run in runs.iter() {
                    if within < run.size {
                        get = (get as u64).min(run.size - within) as usize;
                        off = self.start + run.offset + within;
                        break;
                    }
                    within -= run.size;
                }
            }
            let read = self.file.read_chunk(off, &mut buf[..get]);
            let count = match read {
                Ok(0) => return Err(io::Error::other("image shortened during recovery")),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Ok(n) if n > get => return Err(invalid("invalid read count")),
                v => v?,
            };
            logical += count as u64;
            buf = &mut buf[count..];
        }
        Ok(())
    }
}
#[derive(Debug)]
pub(crate) struct BudgetExceeded;
impl std::fmt::Display for BudgetExceeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("format probe read budget exceeded, narrow the range or filter formats")
    }
}
impl std::error::Error for BudgetExceeded {}

pub(crate) fn charge(bytes: &AtomicU64, count: u64) -> io::Result<()> {
    bytes
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
            left.checked_sub(count)
        })
        .map(|_| ())
        .map_err(|_| io::Error::other(BudgetExceeded))
}

impl Read for View<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = (buf.len() as u64).min(self.len - self.pos) as usize;
        self.read_at(self.pos, &mut buf[..n])?;
        self.pos += n as u64;
        Ok(n)
    }
}
impl Seek for View<'_> {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let n = match from {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos = n
            .filter(|p| *p <= self.len)
            .ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))?;
        Ok(self.pos)
    }
}

/// Concurrent, position-independent reads. A read may return fewer bytes than
/// requested. Zero means end of the image. No method may modify the input.
pub trait ImageSource: Sync {
    fn read_chunk(&self, offset: u64, dest: &mut [u8]) -> io::Result<usize>;
}
impl ImageSource for File {
    fn read_chunk(&self, offset: u64, dest: &mut [u8]) -> io::Result<usize> {
        #[cfg(unix)]
        return std::os::unix::fs::FileExt::read_at(self, dest, offset);
        #[cfg(windows)]
        return std::os::windows::fs::FileExt::seek_read(self, dest, offset);
    }
}

impl ImageSource for tempfile::NamedTempFile {
    fn read_chunk(&self, offset: u64, dest: &mut [u8]) -> io::Result<usize> {
        self.as_file().read_chunk(offset, dest)
    }
}

pub(crate) enum Storage {
    Raw(File),
    Evidence(Box<ewf_image::Image>),
    // A validated boot record replaces only the beginning of this volume.
    // Keep absolute image addresses for directory IDs in embedded volumes.
    Volume {
        source: Box<Storage>,
        base: u64,
        end: u64,
        boot: Box<[u8]>,
    },
}
impl ImageSource for Storage {
    fn read_chunk(&self, offset: u64, dest: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Raw(f) => f.read_chunk(offset, dest),
            Self::Evidence(img) => img.read_at(dest, offset).map_err(io::Error::other),
            Self::Volume {
                source,
                base,
                end,
                boot,
            } => {
                if offset < *base || offset >= *end {
                    return Ok(0);
                }
                let pos = offset - base;
                if pos < boot.len() as u64 {
                    // Short reads let View continue across the boundary without
                    // requiring the original damaged bytes to be readable.
                    return (&boot[pos as usize..]).read(dest);
                }
                let n = (*end - offset).min(dest.len() as u64) as usize;
                source.read_chunk(offset, &mut dest[..n])
            }
        }
    }
}

struct Segment {
    file: File,
    size: u64,
    modified: Option<std::time::SystemTime>,
}
impl Segment {
    fn open(path: &std::path::Path) -> io::Result<Self> {
        if !path.metadata()?.is_file() {
            return Err(invalid("expected a regular, seekable image file"));
        }
        let file = File::open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(invalid("expected a regular, seekable image file"));
        }
        Ok(Self {
            file,
            size: meta.len(),
            modified: meta.modified().ok(),
        })
    }
}

/// Metadata checks catch accidental modifications, but cannot enforce a snapshot.
/// Hold each handle open from discovery through publication, including split EWF
/// input. A renamed path must never cause a different image to be read.
pub(crate) struct Snapshot {
    pub file: Storage,
    pub size: u64,
    parts: Vec<Segment>,
}
impl Snapshot {
    /// Inspect a file itself without interpreting its suffix as an image container.
    pub(crate) fn raw(path: &std::path::Path) -> io::Result<Self> {
        Self::single(Segment::open(path)?)
    }
    fn single(first: Segment) -> io::Result<Self> {
        Ok(Self {
            size: first.size,
            file: Storage::Raw(first.file.try_clone()?),
            parts: vec![first],
        })
    }
    pub fn open(path: &std::path::Path) -> io::Result<Self> {
        let first = Segment::open(path)?;
        let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
        if !matches!(ext.to_ascii_lowercase().as_str(), "e01" | "s01" | "ex01") {
            return Self::single(first);
        }
        let prefix = &ext[..ext.len() - 2];
        let mut parts = vec![first];
        let mut readers = vec![(path.to_owned(), parts[0].file.try_clone()?)];
        for number in 2..=100 {
            let suffix = if number == 100 {
                if ext.as_bytes()[0].is_ascii_lowercase() {
                    "aa".into()
                } else {
                    "AA".into()
                }
            } else {
                format!("{number:02}")
            };
            let next = path.with_extension(format!("{prefix}{suffix}"));
            match next.symlink_metadata() {
                Ok(m) if !m.is_file() || crate::is_link(&m) => {
                    return Err(invalid("expected regular EWF segments"));
                }
                Ok(_) => (),
                Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                Err(e) => return Err(e),
            }
            if number == 100 {
                return Err(invalid(
                    "more than 99 EWF segments, export a raw image first",
                ));
            }
            let part = Segment::open(&next)?;
            readers.push((next, part.file.try_clone()?));
            parts.push(part);
        }
        let options = ewf_image::OpenOptions::default()
            .with_strictness(ewf_image::OpenStrictness::Strict)
            .with_chunk_cache_size_bytes(16 << 20)
            .with_table_entry_cache_size_bytes(8 << 20);
        let image = ewf_image::Image::open_readers_with_options(readers, options)
            .map_err(io::Error::other)?;
        if image.number_of_segments() != parts.len() || image.media_size() == 0 {
            return Err(invalid("incomplete EWF image or empty media"));
        }
        let result = Self {
            size: image.media_size(),
            file: Storage::Evidence(Box::new(image)),
            parts,
        };
        result.check()?;
        Ok(result)
    }
    /// Restrict a pinned snapshot to one volume and supply its validated
    /// boot record in memory. Physical handles are retained for check().
    pub(crate) fn with_volume_boot(
        self,
        base: u64,
        length: u64,
        boot: Vec<u8>,
    ) -> io::Result<Self> {
        if boot.is_empty() {
            return Err(invalid("invalid volume boot overlay"));
        }
        self.bounded_volume(base, length, boot)
    }
    /// Keep the pinned handles and absolute record IDs, but never permit
    /// a filesystem to read bytes from outside its selected partition.
    pub(crate) fn within(self, base: u64, length: u64) -> io::Result<Self> {
        self.bounded_volume(base, length, Vec::new())
    }
    fn bounded_volume(mut self, base: u64, length: u64, boot: Vec<u8>) -> io::Result<Self> {
        let end = base
            .checked_add(length)
            .filter(|&n| n <= self.size)
            .ok_or_else(|| invalid("boot overlay outside image"))?;
        if length == 0 || boot.len() as u64 > length || matches!(self.file, Storage::Volume { .. })
        {
            return Err(invalid("invalid volume boot overlay"));
        }
        self.check()?;
        self.file = Storage::Volume {
            source: Box::new(self.file),
            base,
            end,
            boot: boot.into_boxed_slice(),
        };
        self.size = end;
        Ok(self)
    }

    /// Bypass any virtual boot bytes when reading NTFS streams. A corrupt
    /// mapping pair can refer to cluster zero, even for a user file.
    pub(crate) fn original(&self) -> &Storage {
        match &self.file {
            Storage::Volume { source, .. } => source,
            file => file,
        }
    }

    /// Identify the handles used by this run without saving paths in the output.
    /// This catches accidental source substitutions. It is not a content hash.
    pub(crate) fn identity(&self) -> io::Result<String> {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update([match self.file {
            Storage::Raw(_) => 0u8,
            Storage::Evidence(_) => 1,
            Storage::Volume { .. } => {
                return Err(invalid("cannot resume a scan on a boot overlay"));
            }
        }]);
        hash.update(self.size.to_le_bytes());
        for segment in &self.parts {
            let meta = segment.file.metadata()?;
            hash.update(meta.len().to_le_bytes());
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                hash.update(meta.dev().to_le_bytes());
                hash.update(meta.ino().to_le_bytes());
                hash.update(meta.mtime().to_le_bytes());
                hash.update(meta.mtime_nsec().to_le_bytes());
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                hash.update(meta.creation_time().to_le_bytes());
                hash.update(meta.last_write_time().to_le_bytes());
            }
        }
        Ok(format!("{:x}", hash.finalize()))
    }

    pub fn check(&self) -> io::Result<()> {
        for s in &self.parts {
            let meta = s.file.metadata()?;
            if meta.len() != s.size || meta.modified().ok() != s.modified {
                return Err(io::Error::other(
                    "source changed, discard these results and retry on a stable image",
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod overlay_tests {
    use super::*;

    #[test]
    fn volume_overlay_handles_short_reads_and_preserves_physical_bytes() -> io::Result<()> {
        let image = tempfile::NamedTempFile::new()?;
        std::fs::write(image.path(), b"ABCDE1234567890FG")?;
        let snapshot = Snapshot::open(image.path())?.with_volume_boot(5, 10, b"boot".to_vec())?;
        let cancel = Cancel::default();
        let view = View::new(&snapshot.file, 5, snapshot.size - 5, &cancel)?;
        let mut buf = [0; 6];
        view.read_at(2, &mut buf)?;
        assert_eq!(&buf, b"ot5678");
        assert_eq!(snapshot.file.read_chunk(4, &mut buf)?, 0);
        assert_eq!(snapshot.file.read_chunk(14, &mut buf)?, 1);
        assert_eq!(buf[0], b'0');
        assert_eq!(snapshot.file.read_chunk(15, &mut buf)?, 0);
        assert_eq!(snapshot.original().read_chunk(5, &mut buf)?, 6);
        assert_eq!(&buf, b"123456");
        assert_eq!(std::fs::read(image.path())?, b"ABCDE1234567890FG");
        Ok(())
    }
}
