//! Read-only ReiserFS 3.5/3.6 directory and file access.
//! The short key (locality, object number) identifies an object across leaves.
use crate::{Cancel, View, filesystem, invalid, source::Snapshot};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    io::{self, Write},
    path::Path,
};

mod allocation;
mod tree;
use allocation::Volume;
pub(crate) use allocation::probe;

#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    /// Upper 32 bits are the locality, lower 32 bits are the object number.
    pub id: u64,
    /// A display path. Different hard links may share the same ID.
    pub path: String,
    pub size: u64,
    pub deleted: bool,
    pub directory: bool,
    pub recoverable: bool,
}

/// List reachable records, without following symlinks or hidden entries.
pub fn list(image: &Path, base: u64, cancel: &Cancel, visit: impl FnMut(Entry)) -> io::Result<()> {
    list_in(&Snapshot::open(image)?, base, cancel, visit)
}

pub(crate) fn list_in(
    snapshot: &Snapshot,
    base: u64,
    cancel: &Cancel,
    visit: impl FnMut(Entry),
) -> io::Result<()> {
    let mut volume = Volume::open(snapshot, base, cancel)?;
    let catalog = volume.catalog(None)?;
    snapshot.check()?;
    catalog.walk(cancel, visit)?;
    check_cancel(cancel)?;
    snapshot.check()
}

/// Copy a complete, linked regular file to a new path and return its SHA-256.
pub fn recover(
    image: &Path,
    base: u64,
    id: u64,
    destination: &Path,
    cancel: &Cancel,
) -> io::Result<String> {
    recover_in(&Snapshot::open(image)?, base, id, destination, cancel)
}

pub(crate) fn recover_in(
    snapshot: &Snapshot,
    base: u64,
    id: u64,
    destination: &Path,
    cancel: &Cancel,
) -> io::Result<String> {
    let mut volume = Volume::open(snapshot, base, cancel)?;
    let catalog = volume.catalog(Some(id))?;
    let mut found = false;
    catalog.walk(cancel, |e| found |= e.id == id && e.recoverable)?;
    if !found {
        return Err(invalid(
            "no complete live ReiserFS regular file with this ID",
        ));
    }
    snapshot.check()?;
    let mut tmp = filesystem::stage(destination)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0; 256 * 1024];
    for run in catalog.selected {
        let mut done = 0;
        while done < run.len {
            check_cancel(cancel)?;
            let n = (run.len - done).min(buf.len() as u64) as usize;
            let chunk = &mut buf[..n];
            match run.pos {
                Some(pos) => volume.image.read_at(pos + done, chunk)?,
                None => chunk.fill(0),
            }
            tmp.write_all(chunk)?;
            hash.update(chunk);
            done += n as u64;
        }
    }
    filesystem::publish(tmp, destination, snapshot, cancel)?;
    Ok(format!("{:x}", hash.finalize()))
}

/// Visit unallocated runs as absolute byte offsets and byte lengths.
pub fn free_ranges(
    image: &Path,
    base: u64,
    cancel: &Cancel,
    visit: impl FnMut(u64, u64) -> io::Result<()>,
) -> io::Result<()> {
    free_ranges_in(&Snapshot::open(image)?, base, cancel, visit)
}

pub(crate) fn free_ranges_in(
    snapshot: &Snapshot,
    base: u64,
    cancel: &Cancel,
    mut visit: impl FnMut(u64, u64) -> io::Result<()>,
) -> io::Result<()> {
    let mut volume = Volume::open(snapshot, base, cancel)?;
    // The tree walk consumes the allocation bits of all metadata and data it
    // references. Retain the original map for emission only after validation.
    let bitmap = volume.available.clone();
    let bs = volume.bs;
    let blocks = volume.image.len() / bs;
    volume.catalog(None)?;
    drop(volume);
    snapshot.check()?;
    let mut start = None;
    for (i, byte) in bitmap.into_iter().enumerate() {
        if i % 4096 == 0 {
            check_cancel(cancel)?;
        }
        let first = i as u64 * 8;
        if byte == 0 {
            start.get_or_insert(first);
            continue;
        }
        if byte == 0xff && start.is_none() {
            continue;
        }
        for bit in 0..8.min(blocks - first) {
            if byte & (1 << bit) == 0 {
                start.get_or_insert(first + bit);
            } else if let Some(begin) = start.take() {
                visit(base + begin * bs, (first + bit - begin) * bs)?;
                check_cancel(cancel)?;
            }
        }
    }
    if let Some(begin) = start {
        visit(base + begin * bs, (blocks - begin) * bs)?;
    }
    check_cancel(cancel)?;
    snapshot.check()
}

fn check_cancel(cancel: &Cancel) -> io::Result<()> {
    if cancel.cancelled() {
        return Err(io::Error::other("cancelled"));
    }
    Ok(())
}
fn bad(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}
fn unsupported(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, msg)
}
fn le16(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes(b[i..i + 2].try_into().unwrap())
}
fn le32(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
fn le64(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}
