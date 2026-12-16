//! Walk classic ZIP records in logical order. A cursor only owns facts from
//! the already checked prefix. Every trial reads through the proposed runs.
use super::*;
use chain::{Check, Trailer, Window};
use std::{cell::OnceCell, collections::BTreeMap, rc::Rc};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Sizes {
    crc: u32,
    packed: u64,
    unpacked: u64,
}

impl Sizes {
    fn read(bytes: &[u8]) -> Self {
        Self {
            crc: le32(bytes) as u32,
            packed: le32(&bytes[4..]),
            unpacked: le32(&bytes[8..]),
        }
    }

    fn signed_descriptor(self, v: &View<'_>, at: u64, limit: u64) -> io::Result<bool> {
        if at + 16 > limit {
            return Ok(false);
        }
        let t = read::<16>(v, at)?;
        Ok(&t[..4] == b"PK\x07\x08" && Self::read(&t[4..]) == self)
    }

    fn agrees(self, actual: Self, descriptor: bool) -> bool {
        (self.crc == actual.crc || (descriptor && self.crc == 0))
            && (self.packed == actual.packed || (descriptor && self.packed == 0))
            && (self.unpacked == actual.unpacked || (descriptor && self.unpacked == 0))
    }
}

// Descriptor writers can leave all three local fields zero. Index independent
// physical copies only as search hints. The eventual mapped descriptor and
// directory must both match, including the CRC of the actual payload.
#[derive(Default)]
struct Hints {
    directory: BTreeMap<u64, Hint>,
    descriptor: BTreeMap<u64, Hint>,
    partial: BTreeMap<u64, Hint>,
}

// A record crossing a unit boundary might have borrowed unrelated bytes.
// Prefer fields contained in one unit. Conflicts at the same priority
// disable the hint, even if a third copy then agrees with the first.
struct Hint {
    intact: bool,
    sizes: Option<Sizes>,
}

impl Hint {
    fn observe(&mut self, intact: bool, sizes: Sizes) {
        if intact && !self.intact {
            self.intact = true;
            self.sizes = Some(sizes);
        } else if self.intact == intact && self.sizes != Some(sizes) {
            self.sizes = None;
        }
    }
}

impl Hints {
    // Without the trailing local offset, a central entry can still
    // supply a complete tuple. Use only a unique tuple with matching
    // flags, method and name length, after stronger evidence fails.
    fn signature(fields: &[u8], name: &[u8]) -> u64 {
        le32(fields) << 16 | le16(name)
    }

    fn scan(s: &Search<'_>) -> io::Result<Self> {
        let mut hints = Self::default();
        let radius = MAX_GAP_BLOCKS * s.block;
        let mut pos = s.header.saturating_sub(radius);
        let end = s.header + s.image.len().min(s.max.min(16 << 20) + radius);
        let mut buf = [0; 16384];
        while end - pos >= 4 {
            let n = (end - pos).min(buf.len() as u64) as usize;
            s.source.read_at(pos, &mut buf[..n])?;
            for i in memchr::memmem::find_iter(&buf[..n], b"PK") {
                if i + 4 > n {
                    break;
                }
                let at = pos + i as u64;
                let in_unit = s.block - (at % s.block + s.block - s.header % s.block) % s.block;
                let (map, key, sizes, intact) = match &buf[i + 2..i + 4] {
                    b"\x01\x02" if (30..46).contains(&in_unit) && end - at >= 30 => {
                        let h = read::<30>(&s.source, at)?;
                        if le16(&h[8..]) & 9 != 8 {
                            continue;
                        }
                        let key = Self::signature(&h[8..], &h[28..]);
                        (&mut hints.partial, key, Sizes::read(&h[16..]), false)
                    }
                    b"\x01\x02" if end - at >= 46 => {
                        let h = read::<46>(&s.source, at)?;
                        if le16(&h[8..]) & 9 != 8 || le16(&h[34..]) != 0 {
                            continue;
                        }
                        (
                            &mut hints.directory,
                            le32(&h[42..]),
                            Sizes::read(&h[16..]),
                            in_unit >= 46,
                        )
                    }
                    b"\x07\x08" if end - at >= 16 => {
                        let h = read::<16>(&s.source, at)?;
                        let sizes = Sizes::read(&h[4..]);
                        // Jumps preserve the residue of the first payload byte.
                        let key = (at % s.block + s.block - sizes.packed % s.block) % s.block;
                        (&mut hints.descriptor, key, sizes, in_unit >= 16)
                    }
                    _ => continue,
                };
                s.spend(128)?;
                if sizes.packed > s.max || sizes.unpacked > CANDIDATE_WORK {
                    continue;
                }
                map.entry(key)
                    .and_modify(|hint| hint.observe(intact, sizes))
                    .or_insert(Hint {
                        intact,
                        sizes: Some(sizes),
                    });
                if map.len() > u16::MAX as usize
                    || hints.directory.len() + hints.partial.len() > u16::MAX as usize
                {
                    return limited();
                }
            }
            pos += n as u64 - 3;
        }
        s.spend(0)?;
        Ok(hints)
    }

    fn get(&self, s: &Search<'_>, off: u64, start: u64, local: &[u8; 30]) -> Option<Sizes> {
        let key = (s.header % s.block + start) % s.block;
        // At equal priority prefer the directory's exact local offset
        // to the descriptor's weaker payload-start residue.
        [self.directory.get(&off), self.descriptor.get(&key)]
            .into_iter()
            .flatten()
            .filter(|hint| hint.sizes.is_some())
            .min_by_key(|hint| !hint.intact)
            .and_then(|hint| hint.sizes)
            .or_else(|| {
                self.partial
                    .get(&Self::signature(&local[6..], &local[26..]))?
                    .sizes
            })
    }
}

#[derive(Clone, Copy)]
struct Payload {
    sizes: Sizes,
    deflate: bool,
    descriptor: bool,
    first: u64,
}

#[derive(Clone, Copy, Default)]
enum Piece {
    #[default]
    Local,
    SplitLocal,
    Data(Payload),
    Descriptor(Sizes),
    Directory {
        start: u64,
        index: u64,
        covered: u64,
    },
}

#[derive(Clone, Default)]
pub(in crate::fragments) struct Cursor {
    pos: u64,
    count: u64,
    expansion: u64,
    piece: Piece,
    // A single bounded scan supplies hints to every branch.
    hints: Rc<OnceCell<Hints>>,
    branch: bool,
}

pub(in crate::fragments) enum Walk {
    Repair(Window, Cursor),
    Rejected,
    Accepted,
}

impl Cursor {
    pub(in crate::fragments) fn chained() -> Self {
        Self {
            branch: true,
            ..Self::default()
        }
    }

    pub(in crate::fragments) fn try_contiguous(&self) -> bool {
        matches!(self.piece, Piece::SplitLocal)
    }

    pub(in crate::fragments) fn tail_descriptor(&self) -> Option<bool> {
        match self.piece {
            Piece::Data(data) if data.deflate || data.first < self.pos => Some(data.descriptor),
            _ => None,
        }
    }

    /// A partial DEFLATE stream need not end or fill the output buffer.
    /// Reject only a decoder error, an early end, or excessive expansion.
    /// This is a filter. The complete mapped stream still needs its CRC.
    pub(in crate::fragments) fn first_slots(
        &self,
        s: &Search<'_>,
        v: &View<'_>,
        first: u64,
        offsets: &[u64],
    ) -> io::Result<Vec<u8>> {
        let mut slots = Vec::new();
        let Piece::Data(data) = self.piece else {
            unreachable!()
        };
        if !data.deflate || self.pos.abs_diff(first) >= s.block {
            return Ok((0..offsets.len() as u8).collect());
        }
        let prefix = first.saturating_sub(self.pos) as usize;
        let skip = self.pos.saturating_sub(first);
        let mut raw = vec![0; prefix + (s.block - skip) as usize];
        if prefix > 0 {
            v.read_at(self.pos, &mut raw[..prefix])?;
        }
        let mut out = [0; 16_384];
        for (slot, &offset) in offsets.iter().enumerate() {
            if s.source.len() - offset < s.block {
                continue;
            }
            s.spend(512 + prefix as u64)?;
            s.source.read_at(offset + skip, &mut raw[prefix..])?;
            let mut z = flate2::Decompress::new(false);
            let status = z.decompress(&raw, &mut out, flate2::FlushDecompress::None);
            s.spend(z.total_out())?;
            if matches!(status, Ok(flate2::Status::Ok | flate2::Status::BufError))
                && z.total_out() <= data.sizes.unpacked
            {
                slots.push(slot as u8);
            }
        }
        Ok(slots)
    }

    pub(in crate::fragments) fn cost(&self, w: &Window) -> u64 {
        let size = w.hi - w.lo;
        match self.piece {
            Piece::Data(data) if data.deflate => size + data.sizes.unpacked,
            _ => size,
        }
    }

    fn field(&self, len: u64) -> Window {
        Window::without_crc(self.pos, self.pos + len)
    }

    /// Return at the first damaged field. The next jump cannot precede
    /// this cursor, so later trials need not re-inflate earlier members.
    pub(in crate::fragments) fn advance(
        mut self,
        s: &mut Search<'_>,
        v: &View<'_>,
    ) -> io::Result<Walk> {
        loop {
            s.spend(128)?;
            let damage = match self.piece {
                Piece::Local | Piece::SplitLocal => self.local(s, v)?,
                Piece::Data(data) => self.payload(s, v, data)?,
                Piece::Descriptor(sizes) => {
                    if !sizes.signed_descriptor(v, self.pos, v.len())? {
                        Some(self.field(16))
                    } else {
                        self.pos += 16;
                        self.piece = Piece::Local;
                        None
                    }
                }
                Piece::Directory {
                    start,
                    index,
                    covered,
                } if index < self.count => self.central(s, v, start, index, covered)?,
                Piece::Directory { start, covered, .. } => {
                    // The ordinary ZIP parser separately rejects overlapping
                    // entries. Together these checks require exact coverage
                    // of all local records, even with reordered directory entries.
                    if covered != start {
                        return Ok(Walk::Rejected);
                    }
                    return self.finish(s, v, start);
                }
            };
            if let Some(w) = damage {
                return Ok(Walk::Repair(w, self));
            }
        }
    }

    fn local(&mut self, s: &Search<'_>, v: &View<'_>) -> io::Result<Option<Window>> {
        let p = self.pos;
        if p + 4 > v.len() {
            return Ok(Some(self.field(4)));
        }
        let sig = read::<4>(v, p)?;
        if sig == *b"PK\x01\x02" && self.count != 0 {
            // The final probe follows the central directory, so account for
            // its declared expansion separately before invoking that probe.
            self.expansion = 0;
            self.piece = Piece::Directory {
                start: p,
                index: 0,
                covered: 0,
            };
            return Ok(None);
        }
        if sig != *b"PK\x03\x04" {
            return Ok(Some(self.field(4)));
        }
        // A plausible name or extra length can be assembled from slack.
        // Leave the boundary open until we have tried both the physical
        // successor and the alternative header continuations. The indirect
        // pass already has a fixed mapping and must walk it directly.
        if self.branch
            && matches!(self.piece, Piece::Local)
            && (p + 4).div_ceil(s.block) * s.block < p + 30
        {
            self.piece = Piece::SplitLocal;
            return Ok(Some(self.field(30)));
        }
        if p + 30 > v.len() {
            return Ok(Some(self.field(30)));
        }
        let h = read::<30>(v, p)?;
        let name = le16(&h[26..]);
        let flags = le16(&h[6..]);
        let method = le16(&h[8..]);
        let start = p + 30 + name + le16(&h[28..]);
        if name == 0
            || flags & 1 != 0
            || le16(&h[4..]) > 100
            || !matches!(method, 0 | 8)
            || start + 69 > s.max
            || self.count == u64::from(u16::MAX)
        {
            return Ok(Some(self.field(30)));
        }
        let descriptor = flags & 8 != 0;
        let local = Sizes::read(&h[14..]);
        let sizes = if descriptor {
            let hints = match self.hints.get() {
                Some(hints) => hints,
                None => {
                    let hints = Hints::scan(s)?;
                    self.hints.get_or_init(|| hints)
                }
            };
            let Some(sizes) = hints.get(s, p, start, &h) else {
                return Ok(Some(self.field(30)));
            };
            sizes
        } else {
            local
        };
        if !local.agrees(sizes, descriptor)
            || start + sizes.packed + 69 + 47 * self.count > s.max
            || (method == 0 && sizes.unpacked != sizes.packed)
            || (method == 8
                && (sizes.packed == 0 || self.expansion + sizes.unpacked > CANDIDATE_WORK))
        {
            return Ok(Some(self.field(30)));
        }
        self.count += 1;
        self.pos = start;
        // A short local name may straddle a join just before the
        // payload. Its bytes will be compared to the directory. Never
        // extend the search backwards over an arbitrary extra area.
        let first = (p + 30).div_ceil(s.block) * s.block;
        let split_name = first < start && name <= s.block && le16(&h[28..]) == 0;
        self.piece = Piece::Data(Payload {
            sizes,
            deflate: method == 8,
            descriptor,
            first: if split_name { first } else { start },
        });
        Ok(None)
    }

    fn payload(
        &mut self,
        s: &Search<'_>,
        v: &View<'_>,
        data: Payload,
    ) -> io::Result<Option<Window>> {
        let Payload {
            sizes,
            deflate,
            descriptor,
            first,
        } = data;
        let p = self.pos;
        let end = p + sizes.packed;
        let valid = if end > v.len() {
            false
        } else if deflate {
            let (stream, _) = inflate(s, v, p, end, sizes.unpacked)?;
            stream
                .is_some_and(|a| a.end == end && a.expanded == sizes.unpacked && a.crc == sizes.crc)
        } else {
            let mut crc = crc32fast::Hasher::new();
            let mut buf = [0; 16384];
            let mut pos = p;
            while pos < end {
                let n = (end - pos).min(buf.len() as u64) as usize;
                v.read_at(pos, &mut buf[..n])?;
                crc.update(&buf[..n]);
                pos += n as u64;
            }
            crc.finalize() == sizes.crc
        };
        if !valid {
            let stored = if !deflate {
                Some(p)
            } else if sizes.packed == sizes.unpacked + 5
                && p + 5 <= v.len()
                && p.div_ceil(s.block) == (p + 5).div_ceil(s.block)
                && stored_len(v, p)? == Some(sizes.unpacked)
            {
                Some(p + 5)
            } else {
                None
            };
            // The CRC table assumes the first slot is covered by data.
            // A split name precedes the protected bytes, so re-read the
            // payload through each mapped view in that case.
            let check = stored.filter(|_| first == p).map(|data| Check {
                start: data,
                data,
                end,
                crc: Trailer::Known(sizes.crc),
            });

            return Ok(Some(Window {
                lo: first,
                hi: end,
                check,
            }));
        }
        if deflate {
            self.expansion += sizes.unpacked;
        }
        self.pos = end;
        self.piece = if descriptor {
            Piece::Descriptor(sizes)
        } else {
            Piece::Local
        };

        Ok(None)
    }

    fn central(
        &mut self,
        s: &Search<'_>,
        v: &View<'_>,
        start: u64,
        index: u64,
        covered: u64,
    ) -> io::Result<Option<Window>> {
        let p = self.pos;
        if p + 46 > v.len() {
            return Ok(Some(self.field(46)));
        }
        let h = read::<46>(v, p)?;
        let name = le16(&h[28..]);
        let off = le32(&h[42..]);
        let next = p + 46 + name + le16(&h[30..]) + le16(&h[32..]);
        if &h[..4] != b"PK\x01\x02"
            || le16(&h[34..]) != 0
            || name == 0
            || off + 30 + name > start
            || next + 22 > s.max
        {
            return Ok(Some(self.field(46)));
        }
        let local = read::<30>(v, off)?;
        let method = le16(&local[8..]);
        let desc = le16(&local[6..]) & 8 != 0;
        let sizes = Sizes::read(&h[16..]);
        let end = off + 30 + name + le16(&local[28..]) + sizes.packed;
        if &local[..4] != b"PK\x03\x04"
            || local[6..10] != h[8..12]
            || name != le16(&local[26..])
            || end > start
            || !Sizes::read(&local[14..]).agrees(sizes, desc)
            || le16(&local[6..]) & 1 != 0
            || !matches!(method, 0 | 8)
            || (method == 8 && self.expansion + sizes.unpacked > CANDIDATE_WORK)
            || (desc && !sizes.signed_descriptor(v, end, start)?)
        {
            return Ok(Some(self.field(46)));
        }
        if p + 46 + name > v.len() || !same_name(v, off + 30, p + 46, name)? {
            return Ok(Some(self.field(46 + name)));
        }

        if method == 8 {
            self.expansion += sizes.unpacked;
        }
        self.pos = next;
        self.piece = Piece::Directory {
            start,
            index: index + 1,
            covered: covered + (end - off) + if desc { 16 } else { 0 },
        };
        Ok(None)
    }

    fn finish(self, s: &mut Search<'_>, v: &View<'_>, start: u64) -> io::Result<Walk> {
        let p = self.pos;
        // Do not infer a jump from the unprotected comment length.
        if p + 22 > v.len() {
            return Ok(Walk::Repair(self.field(20), self));
        }
        let e = read::<22>(v, p)?;
        if &e[..4] != b"PK\x05\x06"
            || e[4..8] != [0; 4]
            || le16(&e[8..]) != self.count
            || le16(&e[10..]) != self.count
            || le32(&e[12..]) != p - start
            || le32(&e[16..]) != start
        {
            return Ok(Walk::Repair(self.field(20), self));
        }
        let size = p + 22 + le16(&e[20..]);
        // A trailing unit containing only a comment or the high zero
        // bytes of a small directory offset can match unrelated slack.
        // Require at least one full checked field in the last unit.
        if size > s.max
            || size > v.len()
            || v.runs().is_empty()
            || (size - 1) / s.block > (p + 16) / s.block
        {
            return Ok(Walk::Rejected);
        }
        s.spend(self.expansion)?;
        let found = s.found.is_some();
        s.validate(v, Some(size))?;
        Ok(if (!found && s.found.is_some()) || s.ambiguous {
            Walk::Accepted
        } else {
            Walk::Rejected
        })
    }
}

fn same_name(v: &View<'_>, a: u64, b: u64, len: u64) -> io::Result<bool> {
    let mut x = [0; 512];
    let mut y = [0; 512];
    let mut pos = 0;
    while pos < len {
        let n = (len - pos).min(x.len() as u64) as usize;
        v.read_at(a + pos, &mut x[..n])?;
        v.read_at(b + pos, &mut y[..n])?;
        if x[..n] != y[..n] {
            return Ok(false);
        }
        pos += n as u64;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cancel, ImageSource};

    #[test]
    fn equal_priority_conflicts_disable_the_hint() {
        let a = Sizes::read(&[1; 12]);
        let b = Sizes::read(&[2; 12]);
        let mut hint = Hint {
            intact: false,
            sizes: Some(a),
        };
        hint.observe(false, b);
        assert!(hint.sizes.is_none());
        hint.observe(true, b);
        hint.observe(false, a);
        assert!(hint.sizes == Some(b));
        hint.observe(true, a);
        hint.observe(true, b);
        assert!(hint.sizes.is_none());
    }

    #[test]
    fn prefix_filter_honors_cancel_budget_and_source_failures() -> io::Result<()> {
        let cursor = Cursor {
            piece: Piece::Data(Payload {
                sizes: Sizes::read(&[1; 12]),
                deflate: true,
                descriptor: true,
                first: 0,
            }),
            ..Cursor::default()
        };
        let file = tempfile::tempfile()?;
        for cause in ["cancelled", "limited", "shortened"] {
            file.set_len(1024)?;
            let cancel = Cancel::default();
            let raw = View::new(&file, 0, 1024, &cancel)?;
            let budget = AtomicU64::new(if cause == "limited" {
                1024
            } else {
                CANDIDATE_WORK
            });
            let s = Search::new("zip", &raw, 0, 512, 1024, &budget)?;
            if cause == "cancelled" {
                cancel.cancel();
            } else if cause == "shortened" {
                file.set_len(512)?;
            }
            let err = cursor.first_slots(&s, &raw, 0, &[512, 0]).unwrap_err();
            if cause == "limited" {
                assert!(err.get_ref().is_some_and(|e| e.is::<BudgetExceeded>()));
            } else {
                assert!(err.to_string().contains(cause), "{err}");
            }
        }
        Ok(())
    }

    #[test]
    fn descriptor_scan_propagates_errors_cancellation_and_budget() -> io::Result<()> {
        struct Source<'a> {
            cancel: &'a Cancel,
            case: &'a str,
        }
        impl ImageSource for Source<'_> {
            fn read_chunk(&self, offset: u64, dst: &mut [u8]) -> io::Result<usize> {
                // Only the hints index reads before the candidate header.
                if offset == 0 {
                    if self.case == "failed" {
                        return Err(io::Error::other("failed"));
                    }
                    self.cancel.cancel();
                }
                let mut bytes = [0; 2048];
                bytes[512..516].copy_from_slice(b"PK\x03\x04");
                bytes[518] = 8;
                bytes[538] = 1;
                dst.copy_from_slice(&bytes[offset as usize..][..dst.len()]);
                Ok(dst.len())
            }
        }

        for case in ["failed", "cancelled", "limited"] {
            let cancel = Cancel::default();
            let source = Source {
                cancel: &cancel,
                case,
            };
            let raw = View::new(&source, 0, 2048, &cancel)?;
            let budget = AtomicU64::new(if case == "limited" {
                512
            } else {
                CANDIDATE_WORK
            });
            let mut s = Search::new("zip", &raw, 512, 512, raw.len(), &budget)?;
            let v = s.image.clone();
            let err = Cursor::default()
                .advance(&mut s, &v)
                .err()
                .expect("failed descriptor scan");
            if case == "limited" {
                assert!(err.get_ref().is_some_and(|e| e.is::<BudgetExceeded>()));
            } else {
                assert_eq!(err.to_string(), case);
            }
            assert!(s.found.is_none());
        }
        Ok(())
    }
}
