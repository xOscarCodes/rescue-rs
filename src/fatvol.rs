//! Read-only, recursive FAT12/16/32 and exFAT directory recovery.
//!
//! Paths are display hints. Selection uses a reachable directory entry's
//! physical byte offset. Free clusters do not establish that data survived
//! deletion or that a contiguity estimate preserves the original fragments.
use crate::{Cancel, View, filesystem, invalid, source::Snapshot};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    io::{self, Write},
    path::Path,
};

mod allocation;
mod entries;
mod layout;
pub mod unformat;
use allocation::Volume;
use entries::{Record, Slots};
use layout::{Format, Layout};

#[cfg(test)]
mod tests;

#[derive(Serialize, Debug, Clone)]
pub struct Entry {
    /// Absolute byte address of the short FAT or primary exFAT record.
    pub id: u64,
    pub path: String,
    pub size: u64,
    pub deleted: bool,
    pub directory: bool,
    /// True for files with a complete allocation plan, including estimates.
    pub recoverable: bool,
}

fn u16_at(b: &[u8], p: usize) -> u64 {
    u16::from_le_bytes(b[p..p + 2].try_into().unwrap()) as u64
}
fn u32_at(b: &[u8], p: usize) -> u64 {
    u32::from_le_bytes(b[p..p + 4].try_into().unwrap()) as u64
}
fn u64_at(b: &[u8], p: usize) -> u64 {
    u64::from_le_bytes(b[p..p + 8].try_into().unwrap())
}

#[derive(Clone, Copy)]
struct Run {
    at: u64,
    len: u64,
}

struct Directory {
    path: String,
    deleted: bool,
    slots: Slots,
}

struct Plan {
    runs: Vec<Run>,
    initialized: u64,
    size: u64,
}

fn open<'a>(snapshot: &'a Snapshot, base: u64, cancel: &'a Cancel) -> io::Result<Volume<'a>> {
    let len = snapshot
        .size
        .checked_sub(base)
        .ok_or_else(|| invalid("FAT volume starts outside image"))?;
    Volume::open(View::new(&snapshot.file, base, len, cancel)?)
}

fn walk(
    volume: &mut Volume<'_>,
    base: u64,
    target: Option<u64>,
    mut visit: impl FnMut(Entry),
) -> io::Result<Option<Plan>> {
    let mut stack = vec![Directory {
        slots: volume.root()?,
        path: String::new(),
        deleted: false,
    }];
    while let Some(dir) = stack.last_mut() {
        if volume.image.cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        let Some(mut record) = dir.slots.record(&volume.image, volume.layout.kind)? else {
            stack.pop();
            continue;
        };
        let id = base + record.at;
        if !record.directory && target.is_some_and(|n| n != id) {
            continue;
        }
        // A live-looking slot inside a deleted directory is stale too.
        record.deleted |= dir.deleted;
        let path = format!("{}/{}", dir.path, record.name);
        if path.len() > 16_384 {
            return Err(invalid("FAT path limit exceeded"));
        }
        let runs = if record.directory {
            None
        } else {
            volume.file(&record)?
        };
        if target == Some(id) {
            let runs = runs.ok_or_else(|| invalid("not a recoverable FAT file"))?;
            return Ok(Some(Plan {
                runs,
                initialized: record.initialized,
                size: record.size,
            }));
        }
        if target.is_none() {
            visit(Entry {
                id,
                path: path.clone(),
                size: record.size,
                deleted: record.deleted,
                directory: record.directory,
                recoverable: runs.is_some(),
            });
        }
        if record.directory
            && let Some(slots) = volume.directory(&record)?
        {
            if stack.len() >= 64 {
                return Err(invalid("FAT directory depth limit exceeded"));
            }
            stack.push(Directory {
                path,
                slots,
                deleted: record.deleted,
            });
        }
    }
    Ok(None)
}

/// Visit live and deleted entries reachable from the volume at byte `base`.
/// Directories appear before their contents. Treat partial listings as
/// provisional until the function succeeds and verifies the source snapshot.
pub fn list(image: &Path, base: u64, cancel: &Cancel, visit: impl FnMut(Entry)) -> io::Result<()> {
    list_in(&Snapshot::open(image)?, base, cancel, visit)
}

pub(crate) fn list_in(
    snapshot: &Snapshot,
    base: u64,
    cancel: &Cancel,
    visit: impl FnMut(Entry),
) -> io::Result<()> {
    walk(&mut open(snapshot, base, cancel)?, base, None, visit)?;
    snapshot.check()
}

/// Visit maximal free cluster runs in ascending physical order. Arguments to
/// the callback are absolute image byte offset and byte length. Skip disputed
/// FAT entries and use only the active allocation bitmap on exFAT.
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
    visit: impl FnMut(u64, u64) -> io::Result<()>,
) -> io::Result<()> {
    open(snapshot, base, cancel)?.free_ranges(base, visit)?;
    snapshot.check()
}

/// Export one file from a stable image without replacing an existing path.
/// Returns lowercase SHA-256 of the file's logical bytes, excluding slack.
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
    let mut volume = open(snapshot, base, cancel)?;
    let plan = walk(&mut volume, base, Some(id), |_| {})?
        .ok_or_else(|| invalid("FAT file entry not found"))?;
    let mut out = filesystem::stage(destination)?;
    let mut digest = Sha256::new();
    let mut buf = vec![0; 128 * 1024];
    let mut written = 0;
    for run in plan.runs {
        let len = run.len.min(plan.size - written);
        let mut pos = 0;
        while pos < len {
            if cancel.cancelled() {
                return Err(io::Error::other("cancelled"));
            }
            let n = (len - pos).min(buf.len() as u64);
            let initialized = plan.initialized.saturating_sub(written).min(n) as usize;
            if initialized != 0 {
                volume
                    .image
                    .read_at(run.at + pos, &mut buf[..initialized])?;
            }
            // exFAT ValidDataLength can be smaller than DataLength. Never
            // expose stale disk contents beyond the initialized prefix.
            buf[initialized..n as usize].fill(0);
            out.write_all(&buf[..n as usize])?;
            digest.update(&buf[..n as usize]);
            pos += n;
            written += n;
        }
    }
    if written != plan.size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    filesystem::publish(out, destination, snapshot, cancel)?;
    Ok(format!("{:x}", digest.finalize()))
}
