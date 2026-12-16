use crate::{Cancel, fragments::Gap, invalid};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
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
    gap: Option<Gap>,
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
            gap: None,
            probe_bytes_left: None,
        })
    }
    pub(crate) fn with_probe_budget(mut self, remaining: &'a AtomicU64) -> Self {
        self.probe_bytes_left = Some(remaining);
        self
    }
    /// Map a logical file onto two runs of this physical slice. Position
    /// zero and the read budget are preserved, including across reader clones.
    pub(crate) fn skipping(&self, gap: Gap, limit: u64) -> io::Result<Self> {
        if self.gap.is_some()
            || gap.split == 0
            || gap.skip == 0
            || gap.split >= limit
            || gap
                .split
                .checked_add(gap.skip)
                .is_none_or(|p| p >= self.len)
        {
            return Err(invalid("invalid fragment mapping"));
        }
        Ok(Self {
            gap: Some(gap),
            len: limit.min(self.len - gap.skip),
            pos: 0,
            ..self.clone()
        })
    }
    pub(crate) fn gap(&self) -> Option<Gap> {
        self.gap
    }
    /// Read a logical suffix with the same budget, cancellation and gap mapping.
    pub fn suffix(&self, offset: u64) -> io::Result<Self> {
        let len = self
            .len
            .checked_sub(offset)
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        let mut start = self.start + offset;
        let gap = self.gap.and_then(|mut g| {
            if offset >= g.split {
                start += g.skip;
                None
            } else {
                g.split -= offset;
                Some(g)
            }
        });
        Ok(Self {
            start,
            len,
            gap,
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
        let mut logical = pos;
        while !buf.is_empty() {
            if self.cancel.cancelled() {
                return Err(io::Error::other("cancelled"));
            }
            let mut get = buf.len().min(256 * 1024);
            let mut off = self.start + logical;
            if let Some(gap) = self.gap {
                if logical < gap.split {
                    get = (get as u64).min(gap.split - logical) as usize;
                } else {
                    off += gap.skip;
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
}
impl ImageSource for Storage {
    fn read_chunk(&self, offset: u64, dest: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Raw(f) => f.read_chunk(offset, dest),
            Self::Evidence(img) => img.read_at(dest, offset).map_err(io::Error::other),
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
    pub fn open(path: &std::path::Path) -> io::Result<Self> {
        let first = Segment::open(path)?;
        let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
        if !matches!(ext.to_ascii_lowercase().as_str(), "e01" | "s01" | "ex01") {
            return Ok(Self {
                size: first.size,
                file: Storage::Raw(first.file.try_clone()?),
                parts: vec![first],
            });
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
                Ok(m) if !m.is_file() => return Err(invalid("expected regular EWF segments")),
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
