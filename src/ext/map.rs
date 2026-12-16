//! Translate file logical offsets to checked data runs. A missing run reads as zero.
use super::{Inode, Volume, bad, le16, le32, unsupported, volume::crc32c};
use std::{collections::HashSet, io, ops::Range};

const EXTENTS: u64 = 0x80000;
const INLINE: u64 = 0x10000000;

pub(super) enum Data {
    Inline(Vec<u8>),
    Blocks(Vec<Run>),
}

#[derive(PartialEq)]
pub(super) struct Run {
    pub logical: u64,
    pub physical: u64,
    pub count: u64,
}

impl Volume<'_> {
    pub(super) fn map(&self, inode: &Inode) -> io::Result<Data> {
        self.map_with_allocations(inode).map(|(data, _)| data)
    }

    // Replay also needs to exclude indirect pointers and extent tree nodes
    // from the set of writable destination blocks.
    pub(super) fn map_with_allocations(
        &self,
        inode: &Inode,
    ) -> io::Result<(Data, Vec<Range<u64>>)> {
        if inode.encrypted() || inode.flags & (0x4 | 0x100 | 0x200 | 0x200000) != 0 {
            return Err(unsupported(
                "encrypted, compressed or extended-attribute inode",
            ));
        }
        if inode.size > (64u64 << 30) {
            return Err(unsupported("ext file exceeds 64 GiB export limit"));
        }
        if inode.deleted && inode.size == 0 {
            return Err(bad("deleted ext inode has no surviving length"));
        }
        if inode.flags & INLINE != 0 {
            if self.incompat & 0x8000 == 0 || inode.flags & EXTENTS != 0 {
                return Err(bad("inconsistent ext inline data flags"));
            }
            return Ok((Data::Inline(inline_data(inode)?), Vec::new()));
        }
        let mut map = Mapper {
            volume: self,
            inode,
            limit: inode.size.div_ceil(self.bs),
            runs: Vec::new(),
            visited: HashSet::new(),
            allocated: Vec::new(),
        };
        let root = &inode.raw[40..100];
        if inode.flags & EXTENTS != 0 {
            if self.incompat & 0x40 == 0 {
                return Err(bad("ext extent flag on a non-extent volume"));
            }
            map.extents(root, le16(root, 6), 0..1 << 32, true)?;
        } else {
            let mut logical = 0;
            for i in 0usize..15 {
                let depth = i.saturating_sub(11usize) as u32;
                map.indirect(le32(root, i * 4), depth, logical)?;
                logical += (self.bs / 4).pow(depth);
            }
            if map.limit > logical {
                return Err(bad("ext inode exceeds indirect block addressing capacity"));
            }
        }
        // Reject cross-links within the file, including overlaps with its own
        // indirect and extent tree blocks. Unwritten extents count as allocated.
        map.allocated.sort_unstable_by_key(|r| r.start);
        if map
            .allocated
            .windows(2)
            .any(|pair| pair[0].end > pair[1].start)
        {
            return Err(bad("overlapping ext file allocation"));
        }
        if inode.deleted {
            if map.runs.first().is_none_or(|r| r.logical >= map.limit) {
                return Err(bad("deleted ext inode has no surviving block map"));
            }
            // A partially cleared tree must not silently synthesize lost blocks
            // as sparse holes. i_blocks also accounts for an external ACL block.
            let acl = le32(&inode.raw, 104) | le16(&inode.raw, 118) << 32;
            let sectors = le32(&inode.raw, 28) | le16(&inode.raw, 116) << 32;
            let blocks =
                map.allocated.iter().map(|r| r.end - r.start).sum::<u64>() + u64::from(acl != 0);
            let factor = if inode.flags & 0x40000 != 0 {
                1
            } else {
                self.bs / 512
            };
            if blocks * factor != sectors {
                return Err(bad(
                    "deleted ext block map disagrees with inode block count",
                ));
            }
        }
        Ok((Data::Blocks(map.runs), map.allocated))
    }
}

struct Mapper<'a, 'b> {
    volume: &'a Volume<'b>,
    inode: &'a Inode,
    limit: u64,
    runs: Vec<Run>,
    visited: HashSet<u64>,
    allocated: Vec<Range<u64>>,
}

impl Mapper<'_, '_> {
    fn reserve(&mut self, physical: u64, count: u64) -> io::Result<()> {
        if self.allocated.len() >= 262_144 {
            return Err(unsupported("ext file exceeds allocation range limit"));
        }
        self.volume
            .check_range(physical, count, self.inode.deleted)?;
        if let Some(last) = self.allocated.last_mut()
            && last.end == physical
        {
            last.end += count;
        } else {
            self.allocated.push(physical..physical + count);
        }
        Ok(())
    }

    fn node(&mut self, physical: u64) -> io::Result<Vec<u8>> {
        if self.visited.len() >= 65_536 || !self.visited.insert(physical) {
            return Err(bad("excessive or cyclic ext file tree"));
        }
        self.reserve(physical, 1)?;
        self.volume.read_block(physical)
    }

    fn data(&mut self, logical: u64, physical: u64, count: u64, written: bool) -> io::Result<()> {
        self.reserve(physical, count)?;
        if written && logical < self.limit {
            if let Some(last) = self.runs.last_mut()
                && last.logical + last.count == logical
                && last.physical + last.count == physical
            {
                last.count += count;
            } else {
                if self.runs.len() >= 262_144 {
                    return Err(unsupported("ext file exceeds run limit"));
                }
                self.runs.push(Run {
                    logical,
                    physical,
                    count,
                });
            }
        }
        Ok(())
    }

    fn indirect(&mut self, pointer: u64, depth: u32, logical: u64) -> io::Result<()> {
        if logical >= self.limit || pointer == 0 {
            return Ok(());
        }
        if depth == 0 {
            return self.data(logical, pointer, 1, true);
        }
        let bytes = self.node(pointer)?;
        let span = (self.volume.bs / 4).pow(depth - 1);
        for (i, entry) in bytes.as_chunks::<4>().0.iter().enumerate() {
            let start = logical + i as u64 * span;
            if start >= self.limit {
                break;
            }
            self.indirect(le32(entry, 0), depth - 1, start)?;
        }
        Ok(())
    }

    fn extents(
        &mut self,
        node: &[u8],
        depth: u64,
        bounds: Range<u64>,
        root: bool,
    ) -> io::Result<()> {
        let n = le16(node, 2) as usize;
        let max = le16(node, 4) as usize;
        if le16(node, 0) != 0xf30a
            || depth > 5
            || le16(node, 6) != depth
            || max != node.len() / 12 - 1
            || n > max
            || (n == 0 && (!root || depth != 0))
        {
            return Err(bad("malformed ext extent header"));
        }
        if !root && let Some(seed) = self.inode.checksum_seed {
            let tail = (max + 1) * 12;
            if crc32c(seed, &node[..tail]) as u64 != le32(node, tail) {
                return Err(bad("ext extent block checksum mismatch"));
            }
        }
        for i in 0..n {
            let pos = 12 + i * 12;
            let logical = le32(node, pos);
            let next = if i + 1 < n {
                le32(node, pos + 12)
            } else {
                bounds.end
            };
            if logical < bounds.start
                || logical >= next
                || next > bounds.end
                || (!root && i == 0 && logical != bounds.start)
            {
                return Err(bad("invalid ext extent index order or range"));
            }
            if depth > 0 {
                let pointer = le32(node, pos + 4) | le16(node, pos + 8) << 32;
                let child = self.node(pointer)?;
                self.extents(&child, depth - 1, logical..next, false)?;
            } else {
                let length = le16(node, pos + 4);
                let written = length <= 32768;
                let count = if written { length } else { length - 32768 };
                if count == 0 || count > next - logical {
                    return Err(bad("empty or overlapping ext extent"));
                }
                let first = le16(node, pos + 6) << 32 | le32(node, pos + 8);
                self.data(logical, first, count, written)?;
            }
        }
        Ok(())
    }
}

// The first 60 bytes occupy i_block. Any continuation is stored in the
// in-inode system.data xattr, whose value offset is relative to the first entry.
fn inline_data(inode: &Inode) -> io::Result<Vec<u8>> {
    let raw = &inode.raw;
    if raw.len() <= 128 || inode.size > raw.len() as u64 {
        return Err(bad("invalid ext inline data size"));
    }
    let off = 128 + le16(raw, 128) as usize;
    if off + 4 > raw.len() || le32(raw, off) != 0xea020000 {
        return Err(bad("missing ext inline attributes"));
    }
    let entries = &raw[off + 4..];
    let mut pos = 0;
    while pos + 16 <= entries.len() && le32(entries, pos) != 0 {
        let len = entries[pos] as usize;
        let next = (pos + 16 + len).next_multiple_of(4);
        if next > entries.len() {
            break;
        }
        if entries[pos + 1] == 7 && &entries[pos + 16..pos + 16 + len] == b"data" {
            let mut bytes = raw[40..100].to_vec();
            let value = le16(entries, pos + 2) as usize;
            let count = le32(entries, pos + 8) as usize;
            if le32(entries, pos + 4) != 0
                || count > entries.len()
                || (count != 0 && (value < next + 4 || value + count > entries.len()))
                || inode.size > (60 + count) as u64
            {
                return Err(bad("invalid ext inline attribute value"));
            }
            if count != 0 {
                bytes.extend_from_slice(&entries[value..value + count]);
            }
            bytes.truncate(inode.size as usize);
            return Ok(bytes);
        }
        pos = next;
    }
    Err(bad("ext system.data attribute not found"))
}
