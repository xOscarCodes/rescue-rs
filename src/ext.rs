//! Read-only ext2, ext3 and ext4 traversal, export and journal replay to a copy.
//!
//! See `docs/ext.md`, `docs/ext-search.md` and `docs/extjournal.md` for supported features and limits.
use crate::{Cancel, View, filesystem, invalid, source::Snapshot};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    io::{self, Seek, SeekFrom, Write},
    path::Path,
};

mod directory;
mod journal;
mod map;
mod search;
#[cfg(test)]
mod tests;
mod volume;

pub(crate) use journal::replay_in;
pub use journal::{JournalReport, replay_external_journal, replay_journal};
use map::Data;
pub use search::{Superblock, TargetRange, superblocks};
pub(crate) use search::{backup_superblock, checksum_valid, superblock_at, target_ranges_in};
use volume::Volume;

#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    /// Inode number. Hard links share this value. Valid only on the same snapshot.
    pub id: u64,
    /// Lossy display path. Deleted names may be stale.
    pub path: String,
    pub size: u64,
    pub deleted: bool,
    pub directory: bool,
    /// A regular file with a supported and consistent allocation map.
    /// This cannot guarantee deleted bytes have survived.
    pub recoverable: bool,
}

/// Convert zero-based groups and one-based inode numbers into a sorted union
/// of whole block groups, clipping the last group at the volume boundary.
/// An inode's group describes locality only. File extents may be elsewhere.
pub fn target_ranges(
    image: &Path,
    base: u64,
    groups: &[u64],
    inodes: &[u64],
    cancel: &Cancel,
) -> io::Result<Vec<TargetRange>> {
    target_ranges_in(&Snapshot::open(image)?, base, None, groups, inodes, cancel)
}

/// Visit directory entries, then surviving deleted inodes without directory names.
pub fn list(image: &Path, base: u64, cancel: &Cancel, visit: impl FnMut(Entry)) -> io::Result<()> {
    list_in(&Snapshot::open(image)?, base, cancel, visit)
}

pub(crate) fn list_in(
    snapshot: &Snapshot,
    base: u64,
    cancel: &Cancel,
    visit: impl FnMut(Entry),
) -> io::Result<()> {
    Volume::open(snapshot, base, cancel)?.walk(visit)?;
    snapshot.check()
}

/// Emit contiguous free ext data ranges as (absolute byte offset, length).
/// Runs cross block group boundaries when the bitmap and metadata layout allow.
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
    Volume::open(snapshot, base, cancel)?.free_ranges(base, visit)?;
    snapshot.check()
}

/// Export a regular file identified by its inode number to a new destination.
/// The caller selects the destination independently of the displayed path.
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
    let volume = Volume::open(snapshot, base, cancel)?;
    let inode = volume.inode(id)?;
    if id == 2 || !inode.regular() {
        return Err(invalid("not a regular ext file"));
    }
    let mapping = volume.map(&inode)?;
    let mut tmp = filesystem::stage(destination)?;
    let out = tmp.as_file_mut();
    let mut hash = Sha256::new();
    match mapping {
        Data::Inline(bytes) => {
            out.write_all(&bytes)?;
            hash.update(&bytes);
        }
        Data::Blocks(runs) => {
            let mut cursor = 0;
            let mut buf = vec![0; 256 * 1024];
            let zeroes = vec![0u8; buf.len()];
            // The final marker handles an entirely sparse file or a trailing hole.
            for run in runs.iter().map(Some).chain([None]) {
                let start = run.map_or(inode.size, |r| (r.logical * volume.bs).min(inode.size));
                while cursor < start {
                    volume.check_cancel()?;
                    let n = (start - cursor).min(zeroes.len() as u64) as usize;
                    hash.update(&zeroes[..n]);
                    cursor += n as u64;
                }
                let Some(run) = run else { break };
                if cursor == inode.size {
                    break;
                }
                out.seek(SeekFrom::Start(start))?;
                let mut remaining = (run.count * volume.bs).min(inode.size - cursor);
                while remaining > 0 {
                    let n = remaining.min(buf.len() as u64) as usize;
                    let chunk = &mut buf[..n];
                    volume
                        .image
                        .read_at(run.physical * volume.bs + (cursor - start), chunk)?;
                    out.write_all(chunk)?;
                    hash.update(chunk);
                    remaining -= n as u64;
                    cursor += n as u64;
                }
            }
            out.set_len(inode.size)?;
        }
    }
    filesystem::publish(tmp, destination, snapshot, cancel)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn bad(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}
fn unsupported(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, reason)
}
fn le16(b: &[u8], i: usize) -> u64 {
    u16::from_le_bytes([b[i], b[i + 1]]) as u64
}
fn le32(b: &[u8], i: usize) -> u64 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as u64
}

struct Inode {
    raw: Vec<u8>,
    size: u64,
    flags: u64,
    deleted: bool,
    checksum_seed: Option<u32>,
}

impl Inode {
    fn regular(&self) -> bool {
        le16(&self.raw, 0) & 0xf000 == 0x8000
    }
    fn directory(&self) -> bool {
        le16(&self.raw, 0) & 0xf000 == 0x4000
    }
    fn encrypted(&self) -> bool {
        self.flags & 0x800 != 0
    }
}
