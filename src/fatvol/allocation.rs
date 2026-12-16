//! Resolve streams to physical runs. Keep exFAT's allocation authority distinct
//! from its FAT. A contiguous exFAT stream may have completely stale FAT links.
use super::{Format, Layout, Record, Run, Slots, View, invalid, io, u32_at, u64_at};
use std::collections::HashSet;

const MAX_RUNS: usize = 262_144;
const MAX_DIR_BYTES: u64 = 256 << 20;
const MAX_TREE_BYTES: u64 = 512 << 20;
const MAX_CHECKS: u64 = 64 << 20;

struct Page {
    at: u64,
    bytes: [u8; 4096],
}

impl Page {
    fn new() -> Self {
        Self {
            at: u64::MAX,
            bytes: [0; 4096],
        }
    }

    fn get<const N: usize>(&mut self, image: &View<'_>, pos: u64) -> io::Result<[u8; N]> {
        let at = pos & !4095;
        let i = (pos - at) as usize;
        if i + N > self.bytes.len() {
            // A packed 12-bit entry can straddle two pages.
            let mut bytes = [0; N];
            image.read_at(pos, &mut bytes)?;
            return Ok(bytes);
        }
        if self.at != at {
            let n = (image.len() - at).min(self.bytes.len() as u64) as usize;
            image.read_at(at, &mut self.bytes[..n])?;
            self.at = at;
        }
        Ok(self.bytes[i..i + N].try_into().unwrap())
    }
}

pub(super) struct Volume<'a> {
    pub image: View<'a>,
    pub layout: Layout,
    fat: [Page; 2],
    bitmap: Vec<u32>,
    bits: Page,
    // Prevent aliasing the allocation bitmap or re-entering any directory.
    occupied: HashSet<u32>,
    dir_bytes: u64,
    checks: u64,
}

impl<'a> Volume<'a> {
    pub fn open(image: View<'a>) -> io::Result<Self> {
        let mut boot = [0; 512];
        image.read_at(0, &mut boot)?;
        let layout = Layout::parse(&boot, image.len())?;
        Ok(Self {
            image,
            layout,
            fat: [Page::new(), Page::new()],
            bitmap: Vec::new(),
            bits: Page::new(),
            occupied: HashSet::new(),
            checks: 0,
            dir_bytes: 0,
        })
    }

    fn link(&mut self, cluster: u64) -> io::Result<Option<u64>> {
        let layout = &self.layout;
        let mut value = None;
        for i in 0..=usize::from(layout.mirrored) {
            let start = layout.fat + (i as u64) * layout.fat_bytes;
            let page = &mut self.fat[i];
            let link = match layout.kind {
                Format::Fat12 => {
                    let raw = u16::from_le_bytes(page.get(&self.image, start + cluster * 3 / 2)?);
                    (if cluster & 1 == 1 {
                        raw >> 4
                    } else {
                        raw & 0xfff
                    }) as u64
                }
                Format::Fat16 => {
                    u16::from_le_bytes(page.get(&self.image, start + cluster * 2)?) as u64
                }
                Format::Fat32 | Format::Exfat => {
                    let raw =
                        u32::from_le_bytes(page.get(&self.image, start + cluster * 4)?) as u64;
                    if layout.kind == Format::Fat32 {
                        raw & 0x0fff_ffff
                    } else {
                        raw
                    }
                }
            };
            if value.is_some_and(|v| v != link) {
                return Ok(None);
            }
            value = Some(link);
        }
        Ok(value)
    }

    fn bitmap_byte(&mut self, cluster: u64) -> io::Result<u8> {
        let bit = cluster - 2;
        let byte = bit / 8;
        let i = (byte / self.layout.unit) as usize;
        let block = self.layout.offset(u64::from(self.bitmap[i]));
        let [bits] = self
            .bits
            .get(&self.image, block + byte % self.layout.unit)?;
        Ok(bits)
    }

    fn allocated(&mut self, cluster: u64) -> io::Result<bool> {
        Ok(self.bitmap_byte(cluster)? & (1 << ((cluster - 2) % 8)) != 0)
    }

    pub fn free_ranges(
        &mut self,
        base: u64,
        mut visit: impl FnMut(u64, u64) -> io::Result<()>,
    ) -> io::Result<()> {
        // Bootstrap the active bitmap and validate system chains. Free-space
        // scanning only uses allocation metadata, never directory lengths.
        self.root()?;
        let end = 2 + self.layout.count;
        let mut cluster = 2;
        let mut start = None;
        while cluster < end {
            if self.image.cancelled() {
                return Err(io::Error::other("cancelled"));
            }
            let mut step = 1;
            let free = if self.layout.kind == Format::Exfat {
                let bits = self.bitmap_byte(cluster)?;
                let bit = (cluster - 2) % 8;
                if bit == 0 && matches!(bits, 0 | 255) {
                    step = 8.min(end - cluster);
                }
                bits & (1 << bit) == 0
            } else {
                self.layout.is_cluster(cluster) && self.link(cluster)? == Some(0)
            };
            if free {
                start.get_or_insert(cluster);
            } else if let Some(first) = start.take() {
                visit(
                    base + self.layout.offset(first),
                    (cluster - first) * self.layout.unit,
                )?;
            }
            cluster += step;
        }
        if let Some(first) = start {
            visit(
                base + self.layout.offset(first),
                (end - first) * self.layout.unit,
            )?;
        }
        if self.image.cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        Ok(())
    }

    /// None means unsafe or incomplete stream. I/O failures, cancellation and
    /// exhausted work budgets propagate to the caller, even during listing.
    fn map(
        &mut self,
        first: u64,
        count: Option<u64>,
        deleted: bool,
        contiguous: bool,
    ) -> io::Result<Option<Vec<Run>>> {
        if count == Some(0) {
            return Ok((first == 0).then(Vec::new));
        }
        if count.is_some_and(|n| n > self.layout.count) {
            return Ok(None);
        }
        let mut cluster = first;
        let mut runs = Vec::<Run>::new();
        let mut checkpoint = first;
        let mut erased = deleted && self.layout.kind != Format::Exfat;
        let unit = self.layout.unit;
        let limit = count.unwrap_or(MAX_DIR_BYTES / unit).min(self.layout.count);
        for n in 1..=limit {
            self.checks += 1;
            if self.checks > MAX_CHECKS {
                return Err(invalid("FAT cluster validation limit exceeded"));
            }
            if self.image.cancelled() {
                return Err(io::Error::other("cancelled"));
            }
            if !self.layout.is_cluster(cluster)
                || self.occupied.contains(&(cluster as u32))
                || !self.bitmap.is_empty() && self.allocated(cluster)? == deleted
            {
                return Ok(None);
            }
            let at = self.layout.offset(cluster);
            if let Some(last) = runs.last_mut().filter(|r| r.at + r.len == at) {
                last.len += unit;
            } else {
                if runs.len() >= MAX_RUNS {
                    return Err(invalid("FAT extent limit exceeded"));
                }
                runs.push(Run { at, len: unit });
            }
            if contiguous {
                cluster += 1;
                continue;
            }
            let Some(link) = self.link(cluster)? else {
                return Ok(None);
            };
            // For deleted streams with erased links the only estimate we
            // permit is a wholly free, consecutive range, never a partial chain.
            if n == 1 && deleted && link == 0 {
                erased = true;
            }
            if erased {
                if link != 0 {
                    return Ok(None);
                }
                cluster += 1;
                continue;
            }
            if self.layout.end_of_chain(link) {
                return Ok(count.is_none_or(|expected| n == expected).then_some(runs));
            }
            // Brent cycle detection needs one saved cluster, even on huge files.
            if link == checkpoint {
                return Ok(None);
            }
            if n.is_power_of_two() {
                checkpoint = link;
            }
            cluster = link;
        }
        // A chain of the expected length must end in EOC, not another link.
        Ok(((erased || contiguous) && count == Some(limit)).then_some(runs))
    }

    /// Reserve directory/system data, then disallow later cross-references.
    fn reserve(&mut self, runs: &[Run]) -> io::Result<()> {
        for r in runs {
            for cluster in self.clusters(*r) {
                if !self.occupied.insert(cluster) {
                    return Err(invalid("overlapping FAT system or directory streams"));
                }
            }
        }
        Ok(())
    }

    fn clusters(&self, r: Run) -> std::ops::Range<u32> {
        let first = (2 + (r.at - self.layout.heap) / self.layout.unit) as u32;
        first..first + (r.len / self.layout.unit) as u32
    }

    pub fn root(&mut self) -> io::Result<Slots> {
        if let Some(fixed) = self.layout.fixed {
            return Ok(Slots::new(vec![fixed]));
        }
        let runs = self
            .map(self.layout.root, None, false, false)?
            .ok_or_else(|| invalid("invalid or cyclic FAT root chain"))?;
        self.dir_bytes = runs.iter().map(|r| r.len).sum();
        self.reserve(&runs)?;
        if self.layout.kind == Format::Exfat {
            self.load_bitmap(&runs)?;
        }
        Ok(Slots::new(runs))
    }

    fn load_bitmap(&mut self, root: &[Run]) -> io::Result<()> {
        // The root and the bitmap itself must first be read via FAT links.
        // Validate both against the bitmap before exposing directory entries.
        let mut slots = Slots::new(root.to_vec());
        let mut bitmap = None;
        while let Some((_, e)) = slots.read(&self.image)? {
            if e[0] == 0x81 && e[1] == self.layout.active {
                if bitmap.is_some() || u64_at(&e, 24) != self.layout.count.div_ceil(8) {
                    return Err(invalid("invalid or duplicate exFAT allocation bitmap"));
                }
                bitmap = Some((u32_at(&e, 20), u64_at(&e, 24)));
            }
        }
        let (start, size) = bitmap.ok_or_else(|| invalid("missing exFAT allocation bitmap"))?;
        let n = size.div_ceil(self.layout.unit);
        let runs = self
            .map(start, Some(n), false, false)?
            .ok_or_else(|| invalid("invalid exFAT allocation bitmap chain"))?;
        self.reserve(&runs)?;
        // At most 2^20 indices even for a 2^32-cluster volume with 512-byte units.
        self.bitmap = runs.iter().flat_map(|&r| self.clusters(r)).collect();
        for &r in root.iter().chain(&runs) {
            for cluster in self.clusters(r) {
                if !self.allocated(u64::from(cluster))? {
                    return Err(invalid("exFAT system stream marked free"));
                }
            }
        }
        Ok(())
    }

    pub fn file(&mut self, record: &Record) -> io::Result<Option<Vec<Run>>> {
        if record.initialized > record.size {
            return Ok(None);
        }
        let n = record.size.div_ceil(self.layout.unit);
        self.map(record.first, Some(n), record.deleted, record.contiguous)
    }

    pub fn directory(&mut self, record: &Record) -> io::Result<Option<Slots>> {
        let count = if self.layout.kind == Format::Exfat {
            if record.size == 0
                || record.size > MAX_DIR_BYTES
                || record.size != record.initialized
                || !record.size.is_multiple_of(self.layout.unit)
            {
                return Ok(None);
            }
            Some(record.size / self.layout.unit)
        } else {
            // Classic FAT directory entries have no reliable length. When
            // deleted, follow only the first free cluster, never guess more.
            record.deleted.then_some(1)
        };
        let Some(runs) = self.map(record.first, count, record.deleted, record.contiguous)? else {
            return Ok(None);
        };
        if record.deleted && self.layout.kind != Format::Exfat {
            let mut dots = [0; 64];
            self.image.read_at(runs[0].at, &mut dots)?;
            if &dots[..11] != b".          "
                || &dots[32..43] != b"..         "
                || dots[11] & 0x10 == 0
                || dots[43] & 0x10 == 0
                || super::entries::fat_cluster(&dots, self.layout.kind) != record.first
            {
                return Ok(None);
            }
        }
        self.dir_bytes += runs.iter().map(|r| r.len).sum::<u64>();
        if self.dir_bytes > MAX_TREE_BYTES {
            return Err(invalid("FAT directory scan limit exceeded"));
        }
        self.reserve(&runs)?;
        Ok(Some(Slots::new(runs)))
    }
}
