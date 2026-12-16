//! NTFS mapping pairs describe virtual runs with signed, relative LCNs.
use super::{Layout, Potential, bad, le16, le64, record::Attribute};
use crate::View;
use std::{
    cell::{Cell, RefCell},
    io,
};

const COMPRESSED: u16 = 1;
const SPARSE: u16 = 0x8000;
const MAX_RUNS: usize = 131_072;

#[derive(Clone, Copy)]
struct Run {
    start: u64,
    end: u64,
    physical: Option<u64>,
}

pub(super) struct Stream {
    resident: Option<Vec<u8>>,
    runs: Vec<Run>,
    // Original physical cluster ranges, used to exclude metadata before masking.
    occupied: Vec<(u64, u64)>,
    pub size: u64,
    initialized: u64,
    unit: usize,
}

fn number(bytes: &mut &[u8], width: u8, signed: bool) -> io::Result<u64> {
    if !(1..=8).contains(&width) || width as usize > bytes.len() {
        return Err(bad("invalid mapping pair width"));
    }
    let (part, rest) = bytes.split_at(width as usize);
    *bytes = rest;
    let mut buf = if signed && part[part.len() - 1] & 0x80 != 0 {
        [255; 8]
    } else {
        [0; 8]
    };
    buf[..part.len()].copy_from_slice(part);
    Ok(u64::from_le_bytes(buf))
}

impl Stream {
    // A partial stream is only used to locate the next $MFT extent while bootstrapping.
    pub fn decode(g: Layout, mut parts: Vec<&Attribute>, partial: bool) -> io::Result<Self> {
        parts.sort_by_key(|a| a.vcn());
        let a = *parts.first().ok_or_else(|| bad("missing attribute"))?;
        if a.flags & !(COMPRESSED | SPARSE) != 0 {
            return Err(bad("encrypted or unsupported NTFS stream"));
        }
        let size = a.size();
        if let Some(value) = a.value() {
            if parts.len() != 1 {
                return Err(bad("multiple resident values"));
            }
            return Ok(Self {
                resident: Some(value.to_vec()),
                runs: Vec::new(),
                occupied: Vec::new(),
                size,
                initialized: size,
                unit: 0,
            });
        }
        let initialized = le64(&a.raw, 56);
        let allocated = le64(&a.raw, 40);
        if allocated == 0 && parts.len() != 1 {
            return Err(bad("multiple empty NTFS extents"));
        }
        let unit = if a.flags & COMPRESSED != 0 {
            if a.raw[34] != 4 || g.cluster > 4096 {
                return Err(bad("unsupported NTFS compression unit"));
            }
            16 * g.cluster as usize
        } else {
            0
        };
        let mut runs = Vec::new();
        let mut occupied = Vec::new();
        let mut vcn = 0u64;
        for part in parts {
            if part.value().is_some() || part.flags != a.flags || part.vcn() != vcn {
                return Err(bad("missing or overlapping NTFS extent"));
            }
            let mut bytes = &part.raw[le16(&part.raw, 32) as usize..];
            let mut lcn = 0u64;
            loop {
                let Some((&widths, rest)) = bytes.split_first() else {
                    return Err(bad("unterminated runlist"));
                };
                if widths == 0 {
                    break;
                }
                bytes = rest;
                let len = number(&mut bytes, widths & 15, false)?;
                if len == 0 || len > g.clusters - vcn || runs.len() >= MAX_RUNS {
                    return Err(bad("invalid run length or excessive fragmentation"));
                }
                let physical = if widths >> 4 == 0 {
                    if a.flags & (SPARSE | COMPRESSED) == 0 {
                        return Err(bad("hole in a non-sparse stream"));
                    }
                    None
                } else {
                    let delta = number(&mut bytes, widths >> 4, true)? as i64;
                    lcn = lcn
                        .checked_add_signed(delta)
                        .filter(|&start| start <= g.clusters - len)
                        .ok_or_else(|| bad("physical run outside NTFS volume"))?;
                    occupied.push((lcn, lcn + len));
                    Some(lcn * g.cluster)
                };
                runs.push(Run {
                    start: vcn * g.cluster,
                    end: (vcn + len) * g.cluster,
                    physical,
                });
                vcn += len;
            }
            if (vcn == part.vcn() && allocated != 0) || vcn.wrapping_sub(1) != le64(&part.raw, 24) {
                return Err(bad("runlist end and highest VCN disagree"));
            }
        }
        occupied.sort_unstable();
        if occupied.windows(2).any(|r| r[1].0 < r[0].1) {
            return Err(bad("overlapping physical NTFS runs"));
        }
        let covered = vcn * g.cluster;
        if a.flags & (COMPRESSED | SPARSE) != 0 {
            let physical = occupied.iter().map(|(a, b)| b - a).sum::<u64>() * g.cluster;
            if physical != le64(&a.raw, 64) {
                return Err(bad("inconsistent NTFS physical allocation size"));
            }
        }
        if initialized > size
            || size > allocated
            || covered > allocated
            || (!partial && covered != allocated)
            || allocated > g.clusters * g.cluster
            || (unit != 0 && !allocated.is_multiple_of(unit as u64))
        {
            return Err(bad("inconsistent NTFS stream sizes"));
        }
        Ok(Self {
            resident: None,
            runs,
            occupied,
            size: size.min(covered),
            initialized: initialized.min(covered),
            unit,
        })
    }

    pub fn metadata(g: Layout, parts: Vec<&Attribute>, partial: bool) -> io::Result<Self> {
        if parts.iter().any(|a| a.flags != 0) {
            return Err(bad("unsupported NTFS metadata stream flags"));
        }
        let table = parts.iter().any(|a| a.owner == 0 && a.ty == super::DATA);
        let mut stream = Self::decode(g, parts, partial)?;
        if table {
            // Only the initialized prefix of $MFT contains FILE records.
            stream.size = stream.initialized;
        } else if stream.initialized != stream.size {
            return Err(bad("uninitialized NTFS metadata"));
        }
        Ok(stream)
    }

    pub fn first_byte(&self) -> Option<u64> {
        self.runs.first()?.physical
    }

    // A repair writes a contiguous prefix. Knowing only the first LCN is
    // insufficient if a later part of that prefix has been relocated.
    pub fn covers_prefix(&self, at: u64, len: u64) -> bool {
        if self.size < len {
            return false;
        }
        for run in &self.runs {
            if run.physical.and_then(|start| start.checked_sub(run.start)) != Some(at) {
                return false;
            }
            if run.end >= len {
                return true;
            }
        }
        false
    }

    pub fn overlaps(&self, metadata: &Self) -> bool {
        self.occupied.iter().any(|&(start, end)| {
            let i = metadata
                .occupied
                .partition_point(|&(_, stop)| stop <= start);
            metadata.occupied.get(i).is_some_and(|&(pos, _)| pos < end)
        })
    }

    pub fn allocated_as(&self, disk: &View<'_>, bitmap: &Bitmap, used: bool) -> io::Result<bool> {
        for &(start, end) in &self.occupied {
            if !bitmap.check(disk, start, end - start, used)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    // Replace allocated spans in the logical read plan before any data read.
    // TestDisk's calc_percentage counts virtual clusters, including sparse holes.
    // Actual loss only covers initialized logical bytes inside the reused spans.
    pub fn mask_reused(
        &mut self,
        disk: &View<'_>,
        bitmap: &Bitmap,
        cluster: u64,
    ) -> io::Result<Potential> {
        if self.unit != 0 {
            // A compressed cluster can encode many logical clusters. Substituting
            // a hole here could change the interpretation of the whole unit.
            if !self.allocated_as(disk, bitmap, false)? {
                return Err(bad("reused NTFS compression unit"));
            }
            return Ok(Potential::FULL);
        }
        let mut runs = Vec::with_capacity(self.runs.len());
        let mut append = |run| {
            if runs.len() >= MAX_RUNS {
                return Err(bad("excessive NTFS allocation fragmentation"));
            }
            runs.push(run);
            Ok(())
        };
        let mut reused = 0;
        let mut lost_bytes = 0;
        for &run in &self.runs {
            let Some(offset) = run.physical else {
                append(run)?;
                continue;
            };
            let first = offset / cluster;
            let len = (run.end - run.start) / cluster;
            bitmap.spans(disk, first, len, |from, to, allocated| {
                let start = run.start + (from - first) * cluster;
                let end = run.start + (to - first) * cluster;
                if allocated {
                    reused += to - from;
                    lost_bytes += end.min(self.initialized).saturating_sub(start);
                }
                append(Run {
                    start,
                    end,
                    physical: (!allocated).then_some(from * cluster),
                })
            })?;
        }
        if reused == 0 {
            return Ok(Potential::FULL);
        }
        // One cluster occupies at least 512 bytes, so multiplying this
        // volume-bounded count by 100 cannot overflow.
        let total = runs.last().unwrap().end / cluster;
        self.runs = runs;
        Ok(Potential {
            percent: ((total - reused) * 100 / total) as u8,
            lost_bytes,
        })
    }

    fn run(&self, pos: u64) -> io::Result<&Run> {
        self.runs
            .get(self.runs.partition_point(|r| r.end <= pos))
            .ok_or_else(|| bad("missing data run"))
    }

    fn raw(&self, disk: &View<'_>, mut pos: u64, mut out: &mut [u8]) -> io::Result<()> {
        while !out.is_empty() {
            let run = self.run(pos)?;
            let len = (run.end - pos).min(out.len() as u64) as usize;
            let (part, rest) = out.split_at_mut(len);
            match run.physical {
                Some(start) => disk.read_at(start + (pos - run.start), part)?,
                None => part.fill(0),
            }
            pos += len as u64;
            out = rest;
        }
        Ok(())
    }

    pub fn block_size(&self) -> usize {
        if self.unit == 0 {
            128 * 1024
        } else {
            self.unit
        }
    }

    pub fn read(&self, disk: &View<'_>, pos: u64, out: &mut [u8]) -> io::Result<()> {
        if pos > self.size || out.len() as u64 > self.size - pos {
            return Err(bad("read outside NTFS stream"));
        }
        let take = self.initialized.saturating_sub(pos).min(out.len() as u64) as usize;
        let (data, zeros) = out.split_at_mut(take);
        zeros.fill(0);
        if let Some(bytes) = &self.resident {
            data.copy_from_slice(&bytes[pos as usize..pos as usize + take]);
        } else if self.unit == 0 {
            self.raw(disk, pos, data)?;
        } else if !data.is_empty() {
            let unit = self.unit as u64;
            if !pos.is_multiple_of(unit) || take > self.unit {
                return Err(bad("unaligned compressed read"));
            }
            // Each unit is either all raw, all sparse, or compressed bytes
            // followed by padding represented by a sparse suffix.
            let mut end = pos;
            while end < pos + unit {
                let run = self.run(end)?;
                if run.physical.is_none() {
                    if run.end < pos + unit {
                        return Err(bad("invalid compression padding"));
                    }
                    break;
                }
                end = run.end.min(pos + unit);
            }
            if end == pos {
                data.fill(0);
            } else if end == pos + unit {
                self.raw(disk, pos, data)?;
            } else {
                let mut coded = vec![0; (end - pos) as usize];
                self.raw(disk, pos, &mut coded)?;
                super::lznt1::unpack(&coded, data)?;
            }
        }
        Ok(())
    }
}

// One bounded window per bitmap, independent of the size of the source image.
pub(super) struct Bitmap {
    stream: Stream,
    page: RefCell<(u64, Vec<u8>)>,
    work: Cell<u64>,
}

impl Bitmap {
    pub fn new(stream: Stream, bits: u64) -> io::Result<Self> {
        if stream.size < bits.div_ceil(8) {
            return Err(bad("short NTFS allocation bitmap"));
        }
        Ok(Self {
            stream,
            page: RefCell::new((u64::MAX, Vec::new())),
            work: Cell::new(0),
        })
    }

    pub fn stream(&self) -> &Stream {
        &self.stream
    }

    pub fn check(&self, disk: &View<'_>, start: u64, len: u64, used: bool) -> io::Result<bool> {
        self.pages(disk, start, len, |base, bytes| {
            let expected = if used { u8::MAX } else { 0 };
            let left = start.saturating_sub(base);
            let right = (base + bytes.len() as u64 * 8).saturating_sub(start + len);
            if bytes.len() == 1 {
                let mask = (255u8 << left) & (255u8 >> right);
                Ok((bytes[0] ^ expected) & mask == 0)
            } else {
                Ok((bytes[0] ^ expected) >> left == 0
                    && (bytes[bytes.len() - 1] ^ expected) << right == 0
                    && bytes[1..bytes.len() - 1].iter().all(|&b| b == expected))
            }
        })
    }

    // Emit maximal ranges [from, to) of equal bits, including across page boundaries.
    fn spans(
        &self,
        disk: &View<'_>,
        start: u64,
        len: u64,
        mut visit: impl FnMut(u64, u64, bool) -> io::Result<()>,
    ) -> io::Result<()> {
        let end = start + len;
        let mut first = start;
        let mut state = None;
        self.pages(disk, start, len, |mut base, bytes| {
            for &byte in bytes {
                let mut bit = start.saturating_sub(base);
                let limit = (end - base).min(8);
                while bit < limit {
                    let used = byte & (1 << bit) != 0;
                    if let Some(prev) = state
                        && prev != used
                    {
                        visit(first, base + bit, prev)?;
                        first = base + bit;
                    }
                    state = Some(used);
                    let same = if used { byte } else { !byte };
                    bit += (same >> bit).trailing_ones() as u64;
                }
                base += 8;
            }
            Ok(true)
        })?;
        if let Some(used) = state {
            visit(first, end, used)?;
        }
        Ok(())
    }

    // The callback receives the first bit offset and all whole bytes touching
    // the requested range in this page. Return false for an early mismatch.
    fn pages(
        &self,
        disk: &View<'_>,
        start: u64,
        len: u64,
        mut visit: impl FnMut(u64, &[u8]) -> io::Result<bool>,
    ) -> io::Result<bool> {
        const PAGE: u64 = 16384;
        let end = start + len;
        let mut byte = start / 8;
        let mut page = self.page.borrow_mut();
        while byte < end.div_ceil(8) {
            if disk.cancelled() {
                return Err(io::Error::other("cancelled"));
            }
            let at = byte / PAGE * PAGE;
            if page.0 != at {
                let n = PAGE.min(self.stream.size.saturating_sub(at)) as usize;
                if n == 0 {
                    return Err(bad("allocation bitmap overflow"));
                }
                page.1.resize(n, 0);
                self.stream.read(disk, at, &mut page.1)?;
                page.0 = at;
            }
            let next = end.div_ceil(8).min(at + page.1.len() as u64);
            if next <= byte {
                return Err(bad("bitmap bounds"));
            }
            // Limit repeated validation of aliasing or wildly overallocated streams.
            let work = self.work.get() + next - byte;
            if work > 1 << 30 {
                return Err(io::Error::other("NTFS bitmap checking budget exceeded"));
            }
            self.work.set(work);
            let bytes = &page.1[(byte - at) as usize..(next - at) as usize];
            if !visit(byte * 8, bytes)? {
                return Ok(false);
            }
            byte = next;
        }
        Ok(true)
    }
}
