use crate::{Cancel, invalid};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
};
/// Seekable slice of one open read-only file. Positions are relative to this slice.
#[derive(Clone)]
pub struct View<'a> {
    file: &'a File,
    start: u64,
    len: u64,
    pos: u64,
    cancel: &'a Cancel,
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
        let mut off = self.start + pos;
        while !buf.is_empty() {
            if self.cancel.cancelled() {
                return Err(io::Error::other("cancelled"));
            }
            let get = buf.len().min(256 * 1024);
            #[cfg(unix)]
            let read = std::os::unix::fs::FileExt::read_at(self.file, &mut buf[..get], off);
            #[cfg(windows)]
            let read = std::os::windows::fs::FileExt::seek_read(self.file, &mut buf[..get], off);
            let count = match read {
                Ok(0) => return Err(io::Error::other("image shortened during recovery")),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                v => v?,
            };
            off += count as u64;
            buf = &mut buf[count..];
        }
        Ok(())
    }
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
