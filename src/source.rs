use crate::{Cancel, fragments::Gap, invalid};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    sync::atomic::{AtomicU64, Ordering},
};
/// Seekable slice of one open read-only file. Positions are relative to this slice.
#[derive(Clone)]
pub struct View<'a> {
    file: &'a File,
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
    pub fn new(file: &'a File, start: u64, len: u64, cancel: &'a Cancel) -> io::Result<Self> {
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
            #[cfg(unix)]
            let read = std::os::unix::fs::FileExt::read_at(self.file, &mut buf[..get], off);
            #[cfg(windows)]
            let read = std::os::windows::fs::FileExt::seek_read(self.file, &mut buf[..get], off);
            let count = match read {
                Ok(0) => return Err(io::Error::other("image shortened during recovery")),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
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
/// Metadata checks catch accidental modifications, but cannot enforce a snapshot.
pub(crate) struct Snapshot {
    pub file: File,
    pub size: u64,
    modified: Option<std::time::SystemTime>,
}
impl Snapshot {
    pub fn open(path: &std::path::Path) -> io::Result<Self> {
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
    pub fn check(&self) -> io::Result<()> {
        let meta = self.file.metadata()?;
        if meta.len() != self.size || meta.modified().ok() != self.modified {
            return Err(io::Error::other(
                "source changed, discard these results and retry on a stable image",
            ));
        }
        Ok(())
    }
}
