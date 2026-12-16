//! HFS+ and HFSX catalog, forks, allocation map and copy-only journal replay.
//! Copy-only header repair also supports classic HFS.
//! Layouts and special file IDs follow Apple's Technical Note TN1150.
use crate::{Cancel, View, filesystem, invalid, source::Snapshot};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::{self, Write},
    ops::Range,
    path::Path,
};

mod allocation;
mod catalog;
mod journal;
mod repair;
#[cfg(test)]
mod tests;
mod tree;

use allocation::Bitmap;
pub(crate) use journal::replay_in;
pub use journal::{JournalReport, replay_journal};
pub use repair::repair_header;
pub(crate) use repair::{repair_header_in, validate_placement};

#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    /// Catalog node ID, plus 2^32 for the resource fork.
    pub id: u64,
    /// Display only. Resource forks use the suffix "/..namedfork/rsrc".
    pub path: String,
    pub size: u64,
    pub deleted: bool,
    pub directory: bool,
    pub recoverable: bool,
}

/// Visit live catalog records under the root in catalog order.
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
    check_cancel(cancel)?;
    snapshot.check()
}

/// Emit contiguous unallocated runs as absolute byte offsets and lengths.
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
    let mut v = Volume::open(snapshot, base, cancel)?;
    v.storage
        .bitmap
        .free_ranges(&v.image, base, v.free_blocks, visit)?;
    check_cancel(cancel)?;
    snapshot.check()
}

/// Write one complete regular-file fork to a new path and return its SHA-256.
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
    let mut v = Volume::open(snapshot, base, cancel)?;
    let fork = v.lookup(id)?;
    let mut tmp = filesystem::stage(destination)?;
    let mut hash = Sha256::new();
    let mut offset = 0;
    let mut buf = vec![0; 256 * 1024];
    while offset < fork.size {
        let len = (fork.size - offset).min(buf.len() as u64) as usize;
        let chunk = &mut buf[..len];
        fork.read(&v.image, offset, chunk)?;
        tmp.write_all(chunk)?;
        hash.update(chunk);
        offset += len as u64;
    }
    filesystem::publish(tmp, destination, snapshot, cancel)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn check_cancel(cancel: &Cancel) -> io::Result<()> {
    if cancel.cancelled() {
        return Err(io::Error::other("cancelled"));
    }
    Ok(())
}

fn bad(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}
fn unsupported(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, reason)
}
fn be16(b: &[u8], i: usize) -> u16 {
    u16::from_be_bytes(b[i..i + 2].try_into().unwrap())
}
fn be32(b: &[u8], i: usize) -> u32 {
    u32::from_be_bytes(b[i..i + 4].try_into().unwrap())
}
fn be64(b: &[u8], i: usize) -> u64 {
    u64::from_be_bytes(b[i..i + 8].try_into().unwrap())
}

// (catalog ID, fork type, logical start block) -> HFSPlusExtentRecord
type Overflow = HashMap<(u32, u8, u32), [u8; 64]>;
const DATA: u8 = 0;
const RESOURCE: u8 = 0xff;

struct Volume<'a> {
    image: View<'a>,
    free_blocks: u32,
    catalog: Fork,
    storage: Storage,
}

struct Storage {
    bs: u64,
    overflow: Overflow,
    bitmap: Bitmap,
    reserved: Vec<Range<u64>>,
}

// Replay may be needed before the extents tree or bitmap can be opened.
fn volume_header(v: &View<'_>) -> io::Result<([u8; 512], u64)> {
    let mut h = [0; 512];
    v.read_at(1024, &mut h)?;
    let len = header_length(&h, v.len())?;
    Ok((h, len))
}

fn header_length(h: &[u8], available: u64) -> io::Result<u64> {
    if !matches!(&h[..4], b"H+\x00\x04" | b"HX\x00\x05") {
        return Err(bad("invalid HFS+ or HFSX signature/version"));
    }
    let bs = be32(h, 40) as u64;
    let blocks = be32(h, 44);
    let free_blocks = be32(h, 48);
    let len = bs * blocks as u64;
    if bs < 512 || !bs.is_power_of_two() || len < 3072 || len > available || free_blocks > blocks {
        return Err(bad("invalid HFS+ volume geometry"));
    }
    Ok(len)
}

impl<'a> Volume<'a> {
    fn open(s: &'a Snapshot, base: u64, cancel: &'a Cancel) -> io::Result<Self> {
        let available = s
            .size
            .checked_sub(base)
            .ok_or_else(|| invalid("HFS+ volume outside image"))?;
        let (h, len) = volume_header(&View::new(&s.file, base, available, cancel)?)?;
        Self::from_header(View::new(&s.file, base, len, cancel)?, &h)
    }

    // The caller checks header_length before using either header copy.
    fn from_header(image: View<'a>, h: &[u8; 512]) -> io::Result<Self> {
        let len = image.len();
        let bs = be32(h, 40) as u64;
        let blocks = be32(h, 44);
        let free_blocks = be32(h, 48);
        // The extents overflow file must bootstrap using its own inline extents.
        let extents = Fork::parse(&h[192..272], 3, DATA, bs, len, &Overflow::new())?;
        let overflow = tree::overflow(&image, &extents)?;
        let special = |id, pos: usize| Fork::parse(&h[pos..pos + 80], id, DATA, bs, len, &overflow);
        let allocation = special(6, 112)?;
        let catalog = special(4, 272)?;
        let attributes = special(8, 352)?;
        let startup = special(7, 432)?;

        // Allocation units containing boot blocks or the volume headers, all
        // special files and any blocks recorded in the bad-blocks file.
        let mut reserved = vec![
            0..1536u64.div_ceil(bs) * bs,
            len - 1024u64.div_ceil(bs) * bs..len,
        ];
        for fork in [&allocation, &extents, &catalog, &attributes, &startup] {
            reserved.extend(fork.runs.iter().map(|r| r.bytes.clone()));
        }
        for (&(id, _, _), record) in &overflow {
            if id == 5 {
                for extent in record.as_chunks::<8>().0 {
                    let n = be32(extent, 4);
                    if n != 0 {
                        let start = be32(extent, 0) as u64 * bs;
                        reserved.push(start..start + n as u64 * bs);
                    }
                }
            }
        }
        disjoint(&mut reserved)?;
        let mut bitmap = Bitmap::new(allocation, bs, blocks)?;
        for range in &reserved {
            if range.end > len || !bitmap.allocated(&image, range)? {
                return Err(bad("HFS+ metadata outside allocated space"));
            }
        }
        Ok(Self {
            image,
            free_blocks,
            catalog,
            storage: Storage {
                bs,
                overflow,
                bitmap,
                reserved,
            },
        })
    }
}

fn disjoint(ranges: &mut [Range<u64>]) -> io::Result<()> {
    ranges.sort_unstable_by_key(|r| r.start);
    if ranges.windows(2).any(|pair| pair[0].end > pair[1].start) {
        return Err(bad("overlapping HFS+ extents"));
    }
    Ok(())
}

struct Run {
    logical: u64,
    bytes: Range<u64>,
}

struct Fork {
    size: u64,
    runs: Vec<Run>,
}

impl Fork {
    fn parse(
        raw: &[u8],
        id: u32,
        kind: u8,
        bs: u64,
        len: u64,
        overflow: &Overflow,
    ) -> io::Result<Self> {
        let size = be64(raw, 0);
        let blocks = be32(raw, 12);
        let capacity = blocks as u64 * bs;
        if size > capacity || capacity > len {
            return Err(bad("invalid HFS+ fork size"));
        }
        let mut runs = Vec::new();
        let mut covered = 0;
        let mut record = &raw[16..80];
        loop {
            let mut ended = false;
            for e in record.as_chunks::<8>().0 {
                let start = be32(e, 0) as u64 * bs;
                let n = be32(e, 4);
                if n == 0 && start == 0 {
                    ended = true;
                    continue;
                }
                if ended || n == 0 || n > blocks - covered || start > len - n as u64 * bs {
                    return Err(bad("invalid HFS+ extent"));
                }
                if runs.len() == 262_144 {
                    return Err(unsupported("HFS+ fork extent count exceeds limit"));
                }
                runs.push(Run {
                    logical: covered as u64 * bs,
                    bytes: start..start + n as u64 * bs,
                });
                covered += n;
            }
            if covered == blocks {
                break;
            }
            if ended {
                return Err(bad("hole in HFS+ extent record"));
            }
            record = overflow
                .get(&(id, kind, covered))
                .ok_or_else(|| bad("missing HFS+ overflow extents"))?;
        }
        disjoint(&mut runs.iter().map(|r| r.bytes.clone()).collect::<Vec<_>>())?;
        Ok(Self { size, runs })
    }

    // Reads can cross nonadjacent extents, including within one B-tree node.
    fn read(&self, image: &View<'_>, mut pos: u64, mut out: &mut [u8]) -> io::Result<()> {
        if pos > self.size || out.len() as u64 > self.size - pos {
            return Err(bad("read outside HFS+ fork"));
        }
        while !out.is_empty() {
            let i = self.runs.partition_point(|r| r.logical <= pos);
            let run = &self.runs[i - 1];
            let start = run.bytes.start + (pos - run.logical);
            let n = (run.bytes.end - start).min(out.len() as u64) as usize;
            image.read_at(start, &mut out[..n])?;
            pos += n as u64;
            out = &mut out[n..];
        }
        Ok(())
    }
}
