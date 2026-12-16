//! After the single-gap fast path, search in increasing order of the
//! number of jumps needed to repair each record. Only a validated record
//! can advance the search to the next record. Never fill missing bytes.
use super::*;
use std::collections::VecDeque;

mod dense;
pub(super) mod indirect;

#[derive(Clone, Copy)]
pub(super) enum Trailer {
    Png,
    Ogg(u32),
    Gzip(u64),
    Known(u32),
}

impl Trailer {
    fn size(self) -> u64 {
        match self {
            Self::Png => 4,
            Self::Gzip(_) => 8,
            _ => 0,
        }
    }

    fn expected(self, s: &Search<'_>, physical_end: u64) -> io::Result<Option<u32>> {
        Ok(Some(match self {
            Self::Png => u32::from_be_bytes(read(&s.source, physical_end)?),
            Self::Ogg(crc) | Self::Known(crc) => crc,
            Self::Gzip(n) => {
                let t = read::<8>(&s.source, physical_end)?;
                if u32::from_le_bytes(t[4..].try_into().unwrap()) as u64 != n {
                    return Ok(None);
                }
                u32::from_le_bytes(t[..4].try_into().unwrap())
            }
        }))
    }
}

#[derive(Clone, Copy)]
pub(super) struct Check {
    pub start: u64,
    pub data: u64,
    pub end: u64,
    pub crc: Trailer,
}

pub(super) struct Window {
    pub lo: u64,
    pub hi: u64,
    pub check: Option<Check>,
}

impl Window {
    pub fn without_crc(lo: u64, hi: u64) -> Self {
        Self {
            lo,
            hi,
            check: None,
        }
    }
}

// The last run extends up to the first already-used block or the image
// boundary. A subsequent jump can shorten that provisional tail.
#[derive(Clone)]
struct Path {
    runs: Vec<Fragment>,
    split: u64,
}

impl Path {
    fn root(s: &Search<'_>) -> Self {
        Self {
            runs: vec![Fragment {
                offset: s.header,
                size: s.max.min(s.image.len()),
            }],
            split: 0,
        }
    }

    fn tail(&self) -> &Fragment {
        self.runs.last().unwrap()
    }

    fn len(&self) -> u64 {
        self.split + self.tail().size
    }

    fn jump(&mut self, s: &Search<'_>, split: u64, delta: i64) -> Option<(u64, u64)> {
        let used = split - self.split;
        let base = self.tail().offset + used;
        let offset = base.checked_add_signed(delta)?;
        let mut end = s.source.len();
        if offset >= end {
            return None;
        }
        for (i, r) in self.runs.iter().enumerate() {
            let size = if i + 1 == self.runs.len() {
                used
            } else {
                r.size
            };
            if offset < r.offset {
                end = end.min(r.offset);
            } else if offset < r.offset + size {
                return None;
            }
        }
        let old = (self.split, self.tail().size);
        self.runs.last_mut().unwrap().size = used;
        self.runs.push(Fragment {
            offset,
            size: (end - offset).min(s.max - split),
        });
        self.split = split;
        Some(old)
    }

    fn undo(&mut self, old: (u64, u64)) {
        self.runs.pop();
        self.split = old.0;
        self.runs.last_mut().unwrap().size = old.1;
    }
}

/// A prefix CRC table makes a whole-run checksum cost two lookups and
/// a polynomial shift, independent of run length. The CRC of A || C is
/// CRC(A || B || C) XOR shift(CRC(A) XOR CRC(A || B), len(C)). Here the
/// prefix and chosen run can also be in reverse order on disk.
struct CrcTable {
    first: u64,
    initial: u32,
    base: u64,
    prefix: Vec<u32>,
    tail: Vec<u32>,
    check: Check,
}

fn shift(crc: u32, n: u64) -> u32 {
    let mut h = crc32fast::Hasher::new_with_initial(crc);
    h.combine(&crc32fast::Hasher::new_with_initial_len(0, n));
    h.finalize()
}

impl CrcTable {
    fn build(s: &Search<'_>, v: &View<'_>, path: &Path, c: Check) -> io::Result<Option<Self>> {
        let b = s.block;
        let first = (c.data.div_ceil(b) * b).max(path.split + b);
        if first > c.end || first > path.len() || first - c.start > 2 * b || c.end - first > 512 * b
        {
            return Ok(None);
        }
        let mut bytes = vec![0; (first - c.start) as usize];
        v.read_at(c.start, &mut bytes)?;
        let ogg = matches!(c.crc, Trailer::Ogg(_));
        let initial = if ogg {
            bytes[22..26].fill(0);
            for x in &mut bytes {
                *x = x.reverse_bits();
            }
            let mut h = crc32fast::Hasher::new_with_initial(!0);
            h.update(&bytes);
            h.finalize()
        } else {
            crc32fast::hash(&bytes)
        };
        let at = path.tail().offset + (first - path.split);
        let radius = MAX_GAP_BLOCKS * b;
        // Retain the signature's block alignment even when the search
        // extent starts off-grid and the prefix cache is clipped.
        let base = at - radius.min(at / b * b);
        let stop = at
            .saturating_add(c.end - first + radius)
            .min(s.source.len());
        let rem = (c.end % b) as usize;
        let mut bytes = vec![0; b as usize];
        let mut h = crc32fast::Hasher::new();
        let mut prefix = Vec::new();
        let mut tail = Vec::new();
        let mut pos = base;
        while pos <= stop {
            prefix.push(h.clone().finalize());
            let n = (s.source.len() - pos).min(b) as usize;
            s.source.read_at(pos, &mut bytes[..n])?;
            if ogg {
                for x in &mut bytes[..n] {
                    *x = x.reverse_bits();
                }
            }
            tail.push(if n >= rem {
                crc32fast::hash(&bytes[..rem])
            } else {
                0
            });
            h.update(&bytes[..n]);
            if stop - pos < b {
                break;
            }
            pos += b;
        }
        Ok(Some(Self {
            first,
            initial,
            base,
            prefix,
            tail,
            check: c,
        }))
    }

    fn possible(&self, s: &Search<'_>, path: &Path, root: usize) -> io::Result<bool> {
        let c = self.check;
        let b = s.block;
        let first_split = path.split
            - path.runs[root..path.runs.len() - 1]
                .iter()
                .map(|r| r.size)
                .sum::<u64>();
        // Header or trailer itself straddles a jump. Reparse it directly.
        if first_split < self.first || path.split > c.end {
            return Ok(true);
        }
        if c.end + c.crc.size() > path.len() {
            return Ok(false);
        }
        let physical_end = path.tail().offset + (c.end - path.split);
        let Some(expected) = c.crc.expected(s, physical_end)? else {
            return Ok(false);
        };
        let mut state = self.initial;
        let mut pos = first_split - path.runs[root - 1].size;
        for r in &path.runs[root - 1..] {
            let lo = self.first.max(pos);
            let hi = c.end.min(pos + r.size);
            if hi > lo {
                let at = r.offset + (lo - pos);
                let i = ((at - self.base) / b) as usize;
                let count = (hi - lo) / b;
                let j = i + count as usize;
                if count > 0 {
                    state = self.prefix[j] ^ shift(state ^ self.prefix[i], count * b);
                }
                let rem = (hi - lo) % b;
                if rem > 0 {
                    state = self.tail[j] ^ shift(state, rem);
                }
            }
            pos += r.size;
        }
        Ok(state == expected)
    }
}

pub(super) struct Stored {
    pub jump: i64,
    pub size: u64,
    pub expansion: u64,
}

/// Test a single jump to a run before the signature. Reuse the same CRC
/// cache as the multi-run pass, but test the full single-jump radius even
/// if the forward search has already found a plausible mapping.
pub(super) fn earlier(
    s: &mut Search<'_>,
    check: Check,
    last: u64,
    stored: Option<&Stored>,
) -> io::Result<()> {
    let first = check.data.div_ceil(s.block) * s.block;
    let last = last.min(s.image.len()).min((MAX_GAP_BLOCKS - 1) * s.block);
    if s.header < s.block || first > last || check.end > MAX_GAP_BLOCKS * s.block {
        return Ok(());
    }
    let mut path = Path::root(s);
    let table = CrcTable::build(s, &s.image, &path, check)?;
    for i in first / s.block..=last / s.block {
        let split = i * s.block;
        for skip in s.backwards(split) {
            if stored.is_some_and(|m| m.jump != skip) {
                continue;
            }
            s.spend(96)?;
            let Some(prev) = path.jump(s, split, skip) else {
                continue;
            };
            let possible = match &table {
                Some(t) => t.possible(s, &path, 1)?,
                None => true,
            };
            path.undo(prev);
            if possible {
                let view = s.mapped(Gap { split, skip })?;
                if let Some(m) = stored {
                    s.spend(m.expansion)?;
                }
                s.validate(&view, stored.map(|m| m.size))?;
                if s.ambiguous {
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}

const MAX_DEPTH: u64 = 6;
const MAX_PENDING: usize = 256;

/// Estimate C(splits, depth) times the number of possible destinations.
/// Narrow the radius as the number of jumps grows. The total displacement
/// inside a record is bounded by the CRC table's physical margins.
fn radius(splits: u64, blocks: u64, depth: u64, attempts: u64) -> u64 {
    let mut combinations = 1u64;
    for i in 0..depth {
        combinations = combinations.saturating_mul(splits - i) / (i + 1);
    }
    for width in (1..=MAX_GAP_BLOCKS / depth).rev() {
        let mut cost = combinations;
        for i in 1..=depth {
            // -1 would revisit the last block. Disallow jumps of zero.
            let choices = (2 * width - 1).min(blocks.saturating_sub(i));
            cost = cost.saturating_mul(choices);
        }
        if cost <= attempts {
            return width;
        }
    }
    0
}

struct Stage {
    window: Window,
    table: Option<CrcTable>,
    root: usize,
    last: u64,
    width: i64,
    advanced: bool,
    jpeg_overflow: bool,
}

impl Stage {
    fn explore(
        &mut self,
        s: &mut Search<'_>,
        path: &mut Path,
        next: u64,
        depth: u64,
        pending: &mut VecDeque<(Path, Window)>,
    ) -> io::Result<()> {
        let last = (self.last + 1 - depth).min(path.len() / s.block);
        for i in next..=last {
            let split = i * s.block;
            for jump in -self.width..=self.width {
                if matches!(jump, -1 | 0) {
                    continue;
                }
                s.spend(32 + path.runs.len() as u64)?;
                let Some(prev) = path.jump(s, split, jump * s.block as i64) else {
                    continue;
                };
                if depth > 1 {
                    self.explore(s, path, i + 1, depth - 1, pending)?;
                } else {
                    self.test(s, path, pending)?;
                }
                path.undo(prev);
                if s.ambiguous {
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    fn test(
        &mut self,
        s: &mut Search<'_>,
        path: &Path,
        pending: &mut VecDeque<(Path, Window)>,
    ) -> io::Result<()> {
        s.spend(64 * (path.runs.len() - self.root) as u64)?;
        if let Some(table) = &self.table
            && !table.possible(s, path, self.root)?
        {
            return Ok(());
        }
        s.spend(512 + (path.runs.len() as u64).pow(2))?;
        let v = s.source.mapped(path.runs.clone())?;
        match s.key {
            "png" | "ogg" => {
                let w = &self.window;
                let Some(bad) = pages::damage(s, &v, w.lo)? else {
                    s.validate(&v, None)?;
                    self.advanced |= s.found.is_some();
                    return Ok(());
                };
                if bad.lo > w.lo || (w.check.is_none() && bad.check.is_some()) {
                    if pending.len() >= MAX_PENDING {
                        return limited();
                    }
                    pending.push_back((path.clone(), bad));
                    self.advanced = true;
                }
            }
            "jpg" => {
                if let Some(bad) = jpeg::advance(s, &v, Some(path.runs[0].size))?
                    && bad.hi > path.split + s.block
                {
                    // This is a candidate for one *more* jump. A full
                    // queue must not truncate the current depth or conceal
                    // another complete mapping at that same depth.
                    if pending.len() >= MAX_PENDING {
                        self.jpeg_overflow = true;
                    } else {
                        pending.push_back((path.clone(), bad));
                    }
                }
            }
            "gz" | "zip" => {
                archives::validate(s, &v, &self.window)?;
                self.advanced |= s.found.is_some();
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}

pub(super) fn search(s: &mut Search<'_>) -> io::Result<()> {
    let pages = matches!(s.key, "png" | "ogg");
    let window = match s.key {
        "jpg" => jpeg::advance(s, &s.image.clone(), None)?,
        "png" => pages::damage(s, &s.image, 8)?,
        "ogg" if read::<4>(&s.image, 18)? == [0; 4] => pages::damage(s, &s.image, 0)?,
        "gz" | "zip" => archives::window(s)?,
        _ => None,
    };
    let Some(window) = window else { return Ok(()) };
    let b = s.block;
    let blocks = (s.source.len() - s.header % b).div_ceil(b);
    let mut pending = VecDeque::from([(Path::root(s), window)]);
    let jpeg = s.key == "jpg";
    let mut incomplete = None;
    let mut jpeg_depth = 0;
    let mut frontier_size = 1;
    loop {
        // A JPEG decoder may consume many unrelated sectors before it
        // reports an error. Finish all paths with the fewest jumps first.
        // PNG and Ogg advance by validated records and keep depth-first order.
        let entry = if jpeg {
            pending.pop_front()
        } else {
            pending.pop_back()
        };
        let Some((mut path, window)) = entry else {
            break;
        };
        if jpeg {
            let depth = path.runs.len();
            if jpeg_depth != depth {
                jpeg_depth = depth;
                frontier_size = pending.len() as u64 + 1;
            }
            if s.found
                .as_ref()
                .is_some_and(|(_, runs)| runs.len() <= depth)
            {
                return Ok(());
            }
            if incomplete.is_some_and(|n| depth >= n) {
                return limited();
            }
        }
        let first = window.lo.div_ceil(b).max(path.split / b + 1);
        let last = (window.hi.min(s.max) - 1) / b;
        if first > last || first * b > path.len() {
            continue;
        }
        let root = path.runs.len();
        if root >= MAX_RUNS {
            return limited();
        }
        let table = if let Some(c) = window.check {
            let v = if root == 1 {
                s.image.clone()
            } else {
                s.source.mapped(path.runs.clone())?
            };
            CrcTable::build(s, &v, &path, c)?
        } else {
            None
        };
        let attempts = if table.is_some() {
            65_536
        } else {
            // Share the per-stage effort across all viable JPEG prefixes.
            // A single surviving prefix retains the original work allowance.
            (24 << 20) / (window.hi + 2048) / frontier_size
        };
        let splits = last - first + 1;
        let mut stage = Stage {
            window,
            table,
            root,
            last,
            width: 0,
            advanced: false,
            jpeg_overflow: false,
        };
        // Archives already tested one jump. Pages must test one again:
        // a repaired page may be followed by another damaged page.
        let start = if pages || s.key == "jpg" { 1 } else { 2 };
        let depth_limit = if s.key == "jpg" { 1 } else { MAX_DEPTH };
        let wide = dense::covers(&stage, first, b);
        for depth in start..=depth_limit.min(splits).min((MAX_RUNS - root) as u64) {
            stage.width = radius(splits, blocks, depth, attempts) as i64;
            if jpeg && stage.width == 0 {
                return limited();
            }
            if wide && depth > 1 {
                dense::search(s, &mut stage, &path, Some(depth), &mut pending)?;
            } else if stage.width > 0 {
                stage.explore(s, &mut path, first, depth, &mut pending)?;
            }
            // A compressed gzip member has no declared input length.
            // Cover nearby splits with a wider radius even on large images.
            if s.key == "gz" && stage.table.is_none() && last > 8 && depth <= 3 && !s.ambiguous {
                stage.last = 8;
                stage.width = radius(8, blocks, depth, (12 << 20) / (8 * b + 2048)) as i64;
                if stage.width > 0 {
                    stage.explore(s, &mut path, first, depth, &mut pending)?;
                }
                stage.last = last;
            }
            if s.ambiguous {
                return Ok(());
            }
            if stage.advanced {
                break;
            }
        }
        if stage.jpeg_overflow {
            incomplete.get_or_insert(root + 1);
        }
        if !wide && !stage.advanced && stage.table.is_some() {
            dense::search(s, &mut stage, &path, None, &mut pending)?;
            if s.ambiguous {
                return Ok(());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cancel, ImageSource};

    #[test]
    fn chain_search_stops_on_budget_cancel_or_io_failure() -> io::Result<()> {
        struct Source<'a> {
            bytes: Vec<u8>,
            cancel: Option<&'a Cancel>,
            fail: bool,
        }
        impl ImageSource for Source<'_> {
            fn read_chunk(&self, offset: u64, dst: &mut [u8]) -> io::Result<usize> {
                // The CRC table reaches the first physical block after
                // discovering the damaged record.
                if offset == 0 {
                    if self.fail {
                        return Err(io::Error::other("source failed"));
                    }
                    if let Some(cancel) = self.cancel {
                        cancel.cancel();
                    }
                }
                dst.copy_from_slice(&self.bytes[offset as usize..][..dst.len()]);
                Ok(dst.len())
            }
        }
        for expected in ["cancelled", "source failed", "limit"] {
            let cancel = Cancel::default();
            // Force the first checksum trial to read earlier blocks.
            let header = 8 * 512;
            let mut data = vec![0; 20 * 512];
            data[header + 8..header + 12].copy_from_slice(&4096u32.to_be_bytes());
            data[header + 12..header + 16].copy_from_slice(b"IDAT");
            let src = Source {
                bytes: data,
                cancel: (expected == "cancelled").then_some(&cancel),
                fail: expected == "source failed",
            };
            let budget = AtomicU64::new(16 * 1024);
            let raw = View::new(&src, 0, src.bytes.len() as u64, &cancel)?;
            let mut s = Search::new("png", &raw, header as u64, 512, raw.len(), &budget)?;
            let err = search(&mut s).unwrap_err();
            if expected == "limit" {
                assert!(err.get_ref().is_some_and(|e| e.is::<BudgetExceeded>()));
            } else {
                assert_eq!(err.to_string(), expected);
            }
        }
        Ok(())
    }
}
