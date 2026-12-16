//! Geometry, metadata checksums, group descriptors and allocation bitmaps.
use super::{Cancel, Inode, Snapshot, View, bad, invalid, le16, le32, unsupported};
use std::{
    cell::{Cell, RefCell, RefMut},
    io,
    ops::Range,
};

const META_BG: u64 = 0x10;
pub(super) const BIT64: u64 = 0x80;
pub(super) const METADATA_CSUM: u64 = 0x400;
const GDT_CSUM: u64 = 0x10;
const INODE_UNINIT: u64 = 1;
const BLOCK_UNINIT: u64 = 2;

// CRC32C (Castagnoli), with the caller's initial state and no final xor.
pub(super) fn crc32c(mut crc: u32, bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0u32; 256];
        let mut i = 0;
        while i < 256 {
            let mut x = i as u32;
            let mut j = 0;
            while j < 8 {
                x = (x >> 1) ^ if x & 1 != 0 { 0x82f63b78 } else { 0 };
                j += 1;
            }
            table[i] = x;
            i += 1;
        }
        table
    };
    for &b in bytes {
        crc = (crc >> 8) ^ TABLE[((crc as u8) ^ b) as usize];
    }
    crc
}

fn legacy_checksum(uuid: &[u8], number: &[u8], desc: &[u8]) -> u16 {
    let mut crc = 0xffff;
    for &v in uuid
        .iter()
        .chain(number)
        .chain(&desc[..30])
        .chain(&desc[32..])
    {
        crc ^= v as u16;
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 != 0 { 0xa001 } else { 0 };
        }
    }
    crc
}

struct Group {
    blocks: u64,
    inodes: u64,
    table: u64,
    flags: u64,
    blocks_crc: u64,
    inodes_crc: u64,
}

#[derive(Default)]
struct Bitmap {
    location: u64,
    bytes: Vec<u8>,
}

impl Bitmap {
    fn used(&self, bit: u64) -> bool {
        self.bytes[bit as usize / 8] & (1 << (bit % 8)) != 0
    }
}

pub(super) struct Volume<'a> {
    pub image: View<'a>,
    pub bs: u64,
    pub incompat: u64,
    inodes: u64,
    first_inode: u64,
    first_block: u64,
    blocks: u64,
    bpg: u64,
    ipg: u64,
    inode_size: u64,
    groups: Vec<Group>,
    reserved: Vec<Range<u64>>,
    hidden: [u64; 5],
    seed: Option<u32>,
    // A cache for each type avoids rereading a bitmap for every block or inode.
    blocks_cache: RefCell<Bitmap>,
    inodes_cache: RefCell<Bitmap>,
    budget: Cell<u64>,
}

fn is_power(mut n: u64, base: u64) -> bool {
    while n > 1 && n.is_multiple_of(base) {
        n /= base;
    }
    n == 1
}

pub(super) fn has_superblock(sb: &[u8], group: u64) -> bool {
    if group == 0 {
        true
    } else if le32(sb, 92) & 0x200 != 0 {
        group == le32(sb, 588) || group == le32(sb, 592)
    } else {
        le32(sb, 100) & 1 == 0 || [3, 5, 7].into_iter().any(|n| is_power(group, n))
    }
}

impl<'a> Volume<'a> {
    pub(super) fn open(s: &'a Snapshot, base: u64, cancel: &'a Cancel) -> io::Result<Self> {
        Self::open_source(&s.file, s.size, base, cancel)
    }

    pub(super) fn open_source(
        file: &'a dyn crate::ImageSource,
        size: u64,
        base: u64,
        cancel: &'a Cancel,
    ) -> io::Result<Self> {
        let len = size
            .checked_sub(base)
            .ok_or_else(|| invalid("volume starts outside image"))?;
        let image = View::new(file, base, len, cancel)?;
        let mut sb = [0u8; 1024];
        image.read_at(1024, &mut sb)?;
        let rev = le32(&sb, 76);
        if le16(&sb, 56) != 0xef53 || rev > 1 || le32(&sb, 24) > 6 {
            return Err(bad("invalid ext superblock"));
        }
        let bs = 1024 << le32(&sb, 24);
        let compat = le32(&sb, 92);
        let incompat = le32(&sb, 96);
        let ro = le32(&sb, 100);
        // FILETYPE, RECOVER, META_BG, EXTENTS, 64BIT, MMP, FLEX_BG, EA_INODE,
        // CSUM_SEED, LARGEDIR, INLINE_DATA, ENCRYPT, CASEFOLD.
        if incompat & !0x3e7d6 != 0 || ro & 0x200 != 0 || le32(&sb, 28) != le32(&sb, 24) {
            return Err(unsupported(
                "unsupported ext layout (e.g. bigalloc or compression)",
            ));
        }
        let uuid = &sb[104..120];
        let seed = if ro & METADATA_CSUM != 0 {
            if sb[373] != 1 || crc32c(!0, &sb[..1020]) as u64 != le32(&sb, 1020) {
                return Err(bad("ext superblock checksum mismatch"));
            }
            Some(if incompat & 0x2000 != 0 {
                le32(&sb, 624) as u32
            } else {
                crc32c(!0, uuid)
            })
        } else {
            None
        };
        let checksums = seed.is_some() || ro & GDT_CSUM != 0;
        let wide = incompat & BIT64 != 0;
        let blocks = le32(&sb, 4) | if wide { le32(&sb, 336) << 32 } else { 0 };
        let first_block = le32(&sb, 20);
        let bpg = le32(&sb, 32);
        let ipg = le32(&sb, 40);
        let inodes = le32(&sb, 0);
        let first_inode = if rev == 0 { 11 } else { le32(&sb, 84) };
        let inode_size = if rev == 0 { 128 } else { le16(&sb, 88) };
        let desc_size = if wide { le16(&sb, 254) } else { 32 };
        if first_block != u64::from(bs == 1024)
            || blocks <= first_block
            || blocks > len / bs
            || !(8..=bs * 8).contains(&bpg)
            || !(8..=bs * 8).contains(&ipg)
            || !bpg.is_multiple_of(8)
            || !ipg.is_multiple_of(8)
            || !(11..=inodes).contains(&first_inode)
            || !(128..=bs).contains(&inode_size)
            || !inode_size.is_power_of_two()
            || (wide && desc_size != 64)
        {
            return Err(bad("invalid ext volume geometry"));
        }
        let image = View::new(file, base, blocks * bs, cancel)?;
        let count = (blocks - first_block).div_ceil(bpg);
        if count > 262_144 || inodes.div_ceil(ipg) != count {
            return Err(bad("invalid or excessive ext block group count"));
        }
        let table_blocks = (ipg * inode_size).div_ceil(bs);
        let per_block = bs / desc_size;
        let descriptor_blocks = count.div_ceil(per_block);
        let legacy_blocks = if incompat & META_BG == 0 {
            descriptor_blocks
        } else {
            le32(&sb, 260)
        };
        if legacy_blocks > descriptor_blocks {
            return Err(bad("impossible ext descriptor table size"));
        }
        let extra = if compat & 0x10 != 0 {
            le16(&sb, 206)
        } else {
            0
        };
        let mut reserved = Vec::with_capacity(4 * count as usize);
        let mut groups = Vec::with_capacity(count as usize);
        let mut descriptors = vec![0; bs as usize];
        for n in 0..count {
            // With meta_bg each new descriptor block moves to the start of
            // the range it describes, after the superblock if there is one.
            // Copies occupy the second and last groups of that range.
            let start = first_block + n * bpg;
            let super_blocks = u64::from(has_superblock(&sb, n));
            let index = n / per_block;
            let slot = n % per_block;
            let legacy = index < legacy_blocks;
            let copies = if legacy {
                super_blocks * (legacy_blocks + extra)
            } else {
                u64::from(slot <= 1 || slot + 1 == per_block)
            };
            if super_blocks + copies > 0 {
                reserved.push(start..start + super_blocks + copies);
            }
            if slot == 0 {
                let at = if legacy {
                    first_block + 1 + index
                } else {
                    start + super_blocks
                };
                image.read_at(at * bs, &mut descriptors)?;
            }
            let offset = (slot * desc_size) as usize;
            let desc = &mut descriptors[offset..offset + desc_size as usize];
            if checksums {
                let number = (n as u32).to_le_bytes();
                let stored = le16(desc, 30);
                desc[30..32].fill(0);
                let crc = if let Some(seed) = seed {
                    crc32c(crc32c(seed, &number), desc) as u16
                } else {
                    legacy_checksum(uuid, &number, desc)
                };
                if stored != crc as u64 {
                    return Err(bad("ext group descriptor checksum mismatch"));
                }
            }
            let field = |i| le32(desc, i) | if wide { le32(desc, i + 32) << 32 } else { 0 };
            let sum = |i| le16(desc, i) | if wide { le16(desc, i + 32) << 16 } else { 0 };
            let group = Group {
                blocks: field(0),
                inodes: field(4),
                table: field(8),
                flags: if checksums { le16(desc, 18) } else { 0 },
                blocks_crc: sum(24),
                inodes_crc: sum(26),
            };
            for (start, size) in [
                (group.blocks, 1),
                (group.inodes, 1),
                (group.table, table_blocks),
            ] {
                if start <= first_block || start >= blocks || size > blocks - start {
                    return Err(bad("ext group metadata outside volume"));
                }
                reserved.push(start..start + size);
            }
            groups.push(group);
        }
        if incompat & 0x100 != 0 {
            let mmp = le32(&sb, 360) | le32(&sb, 364) << 32;
            if mmp >= blocks {
                return Err(bad("invalid ext MMP location"));
            }
            reserved.push(mmp..mmp + 1);
        }
        reserved.sort_unstable_by_key(|r| r.start);
        if reserved.last().is_some_and(|r| r.end > blocks)
            || reserved.windows(2).any(|w| w[0].end > w[1].start)
        {
            return Err(bad("overlapping or out-of-range ext metadata"));
        }
        // Journal, quota and orphan file inodes may be above s_first_ino.
        let hidden = [224, 576, 580, 620, 640].map(|pos| le32(&sb, pos));
        Ok(Self {
            image,
            bs,
            incompat,
            inodes,
            first_inode,
            first_block,
            blocks,
            bpg,
            ipg,
            inode_size,
            groups,
            reserved,
            hidden,
            seed,
            blocks_cache: RefCell::default(),
            inodes_cache: RefCell::default(),
            budget: Cell::new(32 << 30),
        })
    }

    pub(super) fn check_cancel(&self) -> io::Result<()> {
        if self.image.cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        Ok(())
    }

    // Global limit on metadata I/O and allocation-map work, including hard links.
    pub(super) fn charge(&self, bytes: u64) -> io::Result<()> {
        self.check_cancel()?;
        let left = self
            .budget
            .get()
            .checked_sub(bytes)
            .ok_or_else(|| io::Error::other("ext scan budget exhausted"))?;
        self.budget.set(left);
        Ok(())
    }

    pub(super) fn read_block(&self, block: u64) -> io::Result<Vec<u8>> {
        self.charge(self.bs)?;
        let mut bytes = vec![0; self.bs as usize];
        self.image.read_at(block * self.bs, &mut bytes)?;
        Ok(bytes)
    }

    fn bitmap(&self, g: &Group, inode: bool) -> io::Result<RefMut<'_, Bitmap>> {
        let (cache, location, checksum, bits) = if inode {
            (&self.inodes_cache, g.inodes, g.inodes_crc, self.ipg)
        } else {
            (&self.blocks_cache, g.blocks, g.blocks_crc, self.bpg)
        };
        let mut map = cache.borrow_mut();
        if map.location != location {
            let bytes = self.read_block(location)?;
            if let Some(seed) = self.seed {
                let mask = if self.incompat & BIT64 != 0 {
                    0xffff_ffff
                } else {
                    0xffff
                };
                if crc32c(seed, &bytes[..bits as usize / 8]) as u64 & mask != checksum {
                    return Err(bad("ext allocation bitmap checksum mismatch"));
                }
            }
            *map = Bitmap { location, bytes };
        }
        Ok(map)
    }

    pub(super) fn free_ranges(
        &self,
        base: u64,
        mut visit: impl FnMut(u64, u64) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut run = None;
        for (i, group) in self.groups.iter().enumerate() {
            self.check_cancel()?;
            let start = self.first_block + i as u64 * self.bpg;
            let end = (start + self.bpg).min(self.blocks);
            // BLOCK_UNINIT is only honored for checksummed descriptors. Its
            // logical bitmap is initially empty, except for metadata which
            // may include inode tables and bitmaps belonging to other groups.
            let mut bits = if group.flags & BLOCK_UNINIT == 0 {
                self.bitmap(group, false)?.bytes.clone()
            } else {
                vec![0; self.bs as usize]
            };
            let first = self.reserved.partition_point(|r| r.end <= start);
            for r in self.reserved[first..].iter().take_while(|r| r.start < end) {
                for n in (r.start.max(start) - start)..(r.end.min(end) - start) {
                    bits[n as usize / 8] |= 1 << (n % 8);
                }
            }
            let mut block = start;
            while block < end {
                let index = block - start;
                let shift = index % 8;
                let byte = bits[index as usize / 8] >> shift;
                let n = if byte & 1 == 0 {
                    run.get_or_insert(block);
                    byte.trailing_zeros()
                } else {
                    if let Some(from) = run.take() {
                        self.check_cancel()?;
                        visit(base + from * self.bs, (block - from) * self.bs)?;
                    }
                    byte.trailing_ones()
                };
                block += (n as u64).min(8 - shift);
            }
        }
        if let Some(from) = run {
            self.check_cancel()?;
            visit(base + from * self.bs, (self.blocks - from) * self.bs)?;
        }
        self.check_cancel()
    }

    pub(super) fn check_range(&self, mut block: u64, count: u64, deleted: bool) -> io::Result<()> {
        if block <= self.first_block
            || block >= self.blocks
            || count == 0
            || count > self.blocks - block
        {
            return Err(bad("ext block range outside volume"));
        }
        self.charge(16 + count)?;
        let end = block + count;
        let i = self.reserved.partition_point(|r| r.end <= block);
        if self.reserved.get(i).is_some_and(|r| r.start < end) {
            return Err(bad("ext file points into reserved filesystem metadata"));
        }
        while block < end {
            let group = &self.groups[((block - self.first_block) / self.bpg) as usize];
            let within = (block - self.first_block) % self.bpg;
            let n = (end - block).min(self.bpg - within);
            if group.flags & BLOCK_UNINIT != 0 {
                return Err(bad("ext file points into an uninitialized block group"));
            }
            let map = self.bitmap(group, false)?;
            if (within..within + n).any(|bit| map.used(bit) == deleted) {
                return Err(bad("ext file block allocation mismatch or reuse"));
            }
            block += n;
        }
        Ok(())
    }

    pub(super) fn allocated(&self, id: u64) -> io::Result<bool> {
        if id == 0
            || id > self.inodes
            || (id != 2 && (id < self.first_inode || self.hidden.contains(&id)))
        {
            return Err(bad("invalid or reserved ext inode number"));
        }
        self.inode_bit(id)
    }

    fn inode_bit(&self, id: u64) -> io::Result<bool> {
        let g = &self.groups[((id - 1) / self.ipg) as usize];
        if g.flags & INODE_UNINIT != 0 {
            return Err(bad("uninitialized ext inode group"));
        }
        Ok(self.bitmap(g, true)?.used((id - 1) % self.ipg))
    }

    pub(super) fn inode(&self, id: u64) -> io::Result<Inode> {
        self.read_inode(id, !self.allocated(id)?)
    }

    // Internal journal access must never relax the public export restrictions.
    pub(super) fn journal_inode(&self) -> io::Result<Inode> {
        let id = self.hidden[0];
        if (id != 8 && id < self.first_inode)
            || id > self.inodes
            || self.hidden[1..].contains(&id)
            || !self.inode_bit(id)?
        {
            return Err(bad("invalid or unallocated internal ext journal inode"));
        }
        self.read_inode(id, false)
    }

    fn read_inode(&self, id: u64, deleted: bool) -> io::Result<Inode> {
        let group = &self.groups[((id - 1) / self.ipg) as usize];
        let at = group.table * self.bs + ((id - 1) % self.ipg) * self.inode_size;
        self.charge(self.inode_size)?;
        let mut raw = vec![0; self.inode_size as usize];
        self.image.read_at(at, &mut raw)?;
        if (le16(&raw, 26) == 0) != deleted
            || (le32(&raw, 20) != 0) != deleted
            || le16(&raw, 0) & 0xf000 == 0
        {
            return Err(bad("inconsistent ext inode allocation or deletion state"));
        }
        let checksum_seed = self
            .seed
            .map(|seed| crc32c(crc32c(seed, &(id as u32).to_le_bytes()), &raw[100..104]));
        if let Some(seed) = checksum_seed {
            let low = le16(&raw, 124);
            raw[124..126].fill(0);
            let high = (raw.len() > 128 && le16(&raw, 128) >= 4).then(|| {
                let high = le16(&raw, 130);
                raw[130..132].fill(0);
                high
            });
            let crc = crc32c(seed, &raw) as u64;
            if crc & 0xffff != low || high.is_some_and(|hi| hi != crc >> 16) {
                return Err(bad("ext inode checksum mismatch"));
            }
        }
        let mut size = le32(&raw, 4);
        if le16(&raw, 0) & 0xf000 == 0x8000 || self.incompat & 0x4000 != 0 {
            size |= le32(&raw, 108) << 32;
        }
        Ok(Inode {
            size,
            flags: le32(&raw, 32),
            raw,
            deleted,
            checksum_seed,
        })
    }

    // Batched scan finds nameless deletions after directory slack is overwritten.
    pub(super) fn deleted_candidates(
        &self,
        mut visit: impl FnMut(u64) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut buf = vec![0; 256 * 1024];
        let batch = buf.len() as u64 / self.inode_size;
        for (number, group) in self.groups.iter().enumerate() {
            if group.flags & INODE_UNINIT != 0 {
                continue;
            }
            let first = number as u64 * self.ipg + 1;
            let total = (self.inodes + 1 - first).min(self.ipg);
            for start in (0..total).step_by(batch as usize) {
                let n = (total - start).min(batch);
                self.charge(n * self.inode_size)?;
                let data = &mut buf[..(n * self.inode_size) as usize];
                self.image
                    .read_at(group.table * self.bs + start * self.inode_size, data)?;
                for (i, raw) in data.chunks_exact(self.inode_size as usize).enumerate() {
                    let id = first + start + i as u64;
                    if id >= self.first_inode
                        && !self.hidden.contains(&id)
                        && le16(raw, 0) & 0xf000 == 0x8000
                        && le16(raw, 26) == 0
                        && le32(raw, 20) != 0
                        && !self.allocated(id)?
                    {
                        visit(id)?;
                    }
                }
            }
        }
        self.check_cancel()
    }
}
