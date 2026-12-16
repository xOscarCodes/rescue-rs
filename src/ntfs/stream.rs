//! NTFS mapping pairs describe virtual runs with signed, relative LCNs.
use super::{Layout, bad, le16, le64, record::Attribute};
use crate::View;
use std::{
    cell::{Cell, RefCell},
    io,
};

const COMPRESSED: u16 = 1;
const SPARSE: u16 = 0x8000;
const MAX_RUNS: usize = 131_072;

struct Run {
    start: u64,
    end: u64,
    physical: Option<u64>,
}

pub(super) struct Stream {
    resident: Option<Vec<u8>>,
    runs: Vec<Run>,
    // Sorted physical cluster ranges, used to exclude volume metadata.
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
        const PAGE: u64 = 16384;
        let end = start + len;
        let mut byte = start / 8;
        let mut page = self.page.borrow_mut();
        while byte < end.div_ceil(8) {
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
            let expected = if used { u8::MAX } else { 0 };
            let bytes = &page.1[(byte - at) as usize..(next - at) as usize];
            let left = start.saturating_sub(byte * 8);
            let right = (next * 8).saturating_sub(end);
            if bytes.len() == 1 {
                let mask = (255u8 << left) & (255u8 >> right);
                if (bytes[0] ^ expected) & mask != 0 {
                    return Ok(false);
                }
            } else if (bytes[0] ^ expected) >> left != 0
                || (bytes[bytes.len() - 1] ^ expected) << right != 0
                || bytes[1..bytes.len() - 1].iter().any(|&b| b != expected)
            {
                return Ok(false);
            }
            byte = next;
        }
        Ok(true)
    }
}
