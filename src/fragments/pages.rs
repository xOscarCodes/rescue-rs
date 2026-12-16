//! PNG chunks and Ogg pages both bind a length-delimited record with
//! CRC-32. Cache CRCs at block boundaries to test candidate removals without
//! rereading the entire record for every possible split.
use super::*;
use crc32fast::Hasher;

#[derive(Clone, Copy)]
enum Kind {
    Png,
    Ogg,
    Stored {
        crc: u32,
        skip: i64,
        size: u64,
        expansion: u64,
    },
}

struct Record {
    kind: Kind,
    start: u64, // beginning of the CRC-covered bytes
    data: u64,  // after the length/type or lacing header
    end: u64,   // exclusive, before a PNG CRC
}

impl Record {
    fn extend(&self, v: &View<'_>, mut pos: u64, end: u64, state: &mut Hasher) -> io::Result<()> {
        let mut buf = [0; 16384];
        while pos < end {
            let n = (end - pos).min(buf.len() as u64) as usize;
            let chunk = &mut buf[..n];
            v.read_at(pos, chunk)?;
            if let Kind::Ogg = self.kind {
                // Ogg uses the non-reflected polynomial, starts at 0 and
                // leaves the result uninverted. Zero the checksum field.
                let lo = (self.start + 22).saturating_sub(pos).min(n as u64);
                let hi = (self.start + 26).saturating_sub(pos).min(n as u64);
                chunk[lo as usize..hi as usize].fill(0);
                for b in chunk {
                    *b = b.reverse_bits();
                }
            }
            state.update(&buf[..n]);
            pos += n as u64;
        }
        Ok(())
    }

    fn initial(&self) -> Hasher {
        match self.kind {
            Kind::Png | Kind::Stored { .. } => Hasher::new(),
            Kind::Ogg => Hasher::new_with_initial(!0),
        }
    }

    fn expected(&self, v: &View<'_>, skip: u64) -> io::Result<u32> {
        match self.kind {
            Kind::Stored { crc, .. } => Ok(crc),
            Kind::Png => Ok(u32::from_be_bytes(read(v, self.end + skip)?)),
            Kind::Ogg => Ok(!u32::from_le_bytes(read(v, self.start + 22)?).reverse_bits()),
        }
    }

    fn intact(&self, v: &View<'_>) -> io::Result<bool> {
        let mut crc = self.initial();
        self.extend(v, self.start, self.end, &mut crc)?;
        Ok(crc.finalize() == self.expected(v, 0)?)
    }

    fn search(&self, s: &mut Search<'_>) -> io::Result<()> {
        let first = self.data.div_ceil(s.block) * s.block;
        let trailer = match self.kind {
            Kind::Png => 4,
            Kind::Ogg => 0,
            Kind::Stored { .. } => 1,
        };
        if first + u64::from(trailer == 0) > self.end || self.end + trailer > s.max {
            return Ok(());
        }
        if !matches!(self.kind, Kind::Stored { skip, .. } if skip > 0) {
            use chain::{Check, Trailer};
            let (crc, stored) = match self.kind {
                Kind::Png => (Trailer::Png, None),
                Kind::Ogg => (Trailer::Ogg(self.expected(&s.image, 0)?), None),
                Kind::Stored {
                    crc,
                    skip,
                    size,
                    expansion,
                } => (
                    Trailer::Known(crc),
                    Some(chain::Stored {
                        jump: skip,
                        size,
                        expansion,
                    }),
                ),
            };
            let check = Check {
                start: self.start,
                data: self.data,
                end: self.end,
                crc,
            };
            chain::earlier(
                s,
                check,
                self.end - u64::from(trailer == 0),
                stored.as_ref(),
            )?;
            if s.ambiguous || stored.is_some() {
                return Ok(());
            }
        }
        let (start_skip, skips) = match self.kind {
            Kind::Stored { skip, .. } => (skip as u64 / s.block, skip as u64 / s.block),
            _ => (
                1,
                (s.image.len().saturating_sub(self.end + trailer) / s.block).min(MAX_GAP_BLOCKS),
            ),
        };
        if skips == 0 {
            return Ok(());
        }
        let splits = (self.end - first - u64::from(trailer == 0)) / s.block + 1;
        if splits > 16384 {
            return limited();
        }
        let mut prefixes = Vec::with_capacity((splits + skips) as usize);
        let mut crc = self.initial();
        let mut pos = self.start;
        for i in 0..splits + skips {
            let next = first + i * s.block;
            self.extend(&s.image, pos, next, &mut crc)?;
            pos = next;
            prefixes.push(crc.clone().finalize());
        }
        for k in start_skip..=skips {
            let skip = k * s.block;
            let end = self.end + skip;
            // A PNG data record must have a following chunk. Reject
            // impossible displacements before testing many CRC pairs.
            if matches!(self.kind, Kind::Png) {
                if end + 12 > s.image.len() {
                    break;
                }
                if !read::<4>(&s.image, end + 8)?
                    .iter()
                    .all(u8::is_ascii_alphabetic)
                {
                    continue;
                }
            }
            let expected = self.expected(&s.image, skip)?;
            let last = splits - 1 + k;
            let mut whole = Hasher::new_with_initial(prefixes[last as usize]);
            self.extend(&s.image, first + last * s.block, end, &mut whole)?;
            let physical = whole.finalize();
            s.spend(splits * 64)?;
            for i in 0..splits {
                if i % 256 == 0 {
                    s.spend(0)?;
                }
                let split = first + i * s.block;
                // CRC(A || C) = CRC(A || B || C) XOR
                // shift(CRC(A) XOR CRC(A || B), len(C)).
                let delta = prefixes[i as usize] ^ prefixes[(i + k) as usize];
                let mut shift = Hasher::new_with_initial(delta);
                shift.combine(&Hasher::new_with_initial_len(0, self.end - split));
                if physical ^ shift.finalize() == expected {
                    let v = s.mapped(Gap {
                        split,
                        skip: skip as i64,
                    })?;
                    let expected_size = if let Kind::Stored {
                        size, expansion, ..
                    } = self.kind
                    {
                        s.spend(expansion)?;
                        Some(size)
                    } else {
                        None
                    };
                    s.validate(&v, expected_size)?;
                    if s.ambiguous {
                        return Ok(());
                    }
                }
            }
        }
        Ok(())
    }
}

// Headers or CRC fields can themselves straddle the join. Each one is
// shorter than one allocation unit, leaving at most one possible split.
fn short_field(s: &mut Search<'_>, lo: u64, hi: u64) -> io::Result<()> {
    let split = lo.div_ceil(s.block) * s.block;
    if split == 0 || split > s.image.len() || split >= hi.min(s.max) {
        return Ok(());
    }
    for skip in s.jumps(split) {
        let v = s.mapped(Gap { split, skip })?;
        s.validate(&v, None)?;
        if s.ambiguous {
            break;
        }
    }
    Ok(())
}

/// Start at a previously checked record boundary. A mapped tail may
/// stop short of the next header if it reaches an already used block.
pub(super) fn damage(
    s: &Search<'_>,
    v: &View<'_>,
    mut pos: u64,
) -> io::Result<Option<chain::Window>> {
    use chain::{Check, Trailer, Window};
    for _ in 0..1_000_000 {
        let (record, last, trailer) = if s.key == "png" {
            if pos + 8 > v.len() {
                return Ok(Some(Window::without_crc(pos, pos + 8)));
            }
            let header = read::<8>(v, pos)?;
            let n = u32::from_be_bytes(header[..4].try_into().unwrap()) as u64;
            let end = pos + 8 + n;
            if end + 4 > s.max || !header[4..].iter().all(u8::is_ascii_alphabetic) {
                return Ok(Some(Window::without_crc(pos, pos + 8)));
            }
            (
                Record {
                    kind: Kind::Png,
                    start: pos + 4,
                    data: pos + 8,
                    end,
                },
                &header[4..] == b"IEND",
                4,
            )
        } else {
            if pos + 27 > v.len() {
                return Ok(Some(Window::without_crc(pos, pos + 27)));
            }
            let header = read::<27>(v, pos)?;
            let count = header[26] as usize;
            let data = pos + 27 + count as u64;
            if &header[..5] != b"OggS\0" || data > v.len() {
                return Ok(Some(Window::without_crc(pos, data)));
            }
            let mut sizes = [0; 255];
            v.read_at(pos + 27, &mut sizes[..count])?;
            let end = data + sizes[..count].iter().map(|&b| u64::from(b)).sum::<u64>();
            (
                Record {
                    kind: Kind::Ogg,
                    start: pos,
                    data,
                    end,
                },
                header[5] & 4 != 0,
                0,
            )
        };
        let next = record.end + trailer;
        if next > s.max {
            return Ok(Some(Window::without_crc(pos, record.data)));
        }
        if next > v.len() || !record.intact(v)? {
            let crc = if trailer == 4 {
                Trailer::Png
            } else {
                Trailer::Ogg(record.expected(v, 0)?)
            };
            return Ok(Some(Window {
                lo: pos,
                hi: next,
                check: Some(Check {
                    start: record.start,
                    data: record.data,
                    end: record.end,
                    crc,
                }),
            }));
        }
        if last {
            return Ok(None);
        }
        pos = next;
    }
    limited()
}

pub(super) fn search(s: &mut Search<'_>) -> io::Result<()> {
    let pos = if s.key == "png" { 8 } else { 0 };
    if let Some(w) = damage(s, &s.image, pos)? {
        let Some(check) = w.check else {
            return short_field(s, w.lo, w.hi);
        };
        short_field(s, w.lo, check.data)?;
        if !s.ambiguous {
            let record = Record {
                kind: if s.key == "png" { Kind::Png } else { Kind::Ogg },
                start: check.start,
                data: check.data,
                end: check.end,
            };
            record.search(s)?;
            if !s.ambiguous && s.key == "png" {
                short_field(s, record.end + 1, w.hi)?;
            }
        }
    }
    Ok(())
}

// Chunk CRCs alone do not rule out dropping a complete IDAT chunk.
// Reassemble the zlib stream without allocating a pixel plane and require
// the exact expanded size, including filter bytes and Adam7 pass padding.
pub(super) fn pixels(s: &Search<'_>, v: &View<'_>, size: u64) -> io::Result<bool> {
    let ihdr = read::<13>(v, 16)?;
    let width = u32::from_be_bytes(ihdr[..4].try_into().unwrap()) as u64;
    let height = u32::from_be_bytes(ihdr[4..8].try_into().unwrap()) as u64;
    let channels = match ihdr[9] {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => return Ok(false),
    };
    let bpp = u64::from(ihdr[8]) * channels;
    let passes: &[(u64, u64, u64, u64)] = if ihdr[12] == 0 {
        &[(0, 0, 1, 1)]
    } else {
        &[
            (0, 0, 8, 8),
            (4, 0, 8, 8),
            (0, 4, 4, 8),
            (2, 0, 4, 4),
            (0, 2, 2, 4),
            (1, 0, 2, 2),
            (0, 1, 1, 2),
        ]
    };
    let mut expected = 0u64;
    let mut row_layout = Vec::with_capacity(passes.len());
    for &(x, y, dx, dy) in passes {
        let cols = width.saturating_sub(x).div_ceil(dx);
        let rows = height.saturating_sub(y).div_ceil(dy);
        if cols > 0 && rows > 0 {
            let stride = 1 + (cols * bpp).div_ceil(8);
            expected = expected.saturating_add(stride.saturating_mul(rows));
            row_layout.push((stride, rows));
        }
    }
    if expected > CANDIDATE_WORK {
        return limited();
    }
    let mut next_filter = 0u64;
    let mut pass = 0;
    let mut z = flate2::Decompress::new(true);
    let mut input = [0; 16384];
    let mut output = [0; 16384];
    let mut done = false;
    let mut pos = 8;
    while pos + 12 <= size {
        let header = read::<8>(v, pos)?;
        let n = u32::from_be_bytes(header[..4].try_into().unwrap()) as u64;
        let end = pos + 8 + n;
        pos += 8;
        if &header[4..] == b"IDAT" {
            while pos < end {
                if done {
                    return Ok(false);
                }
                let count = (end - pos).min(input.len() as u64) as usize;
                v.read_at(pos, &mut input[..count])?;
                let mut data = &input[..count];
                loop {
                    let (before, out) = (z.total_in(), z.total_out());
                    let Ok(status) = z.decompress(data, &mut output, flate2::FlushDecompress::None)
                    else {
                        return Ok(false);
                    };
                    let produced = z.total_out() - out;
                    s.spend(produced)?;
                    if z.total_out() > expected {
                        return Ok(false);
                    }
                    while next_filter < z.total_out() {
                        if output[(next_filter - out) as usize] > 4 {
                            return Ok(false);
                        }
                        let (stride, rows) = &mut row_layout[pass];
                        next_filter += *stride;
                        *rows -= 1;
                        if *rows == 0 {
                            pass += 1;
                        }
                    }
                    data = &data[(z.total_in() - before) as usize..];
                    if status == flate2::Status::StreamEnd {
                        if !data.is_empty() {
                            return Ok(false);
                        }
                        done = true;
                        break;
                    }
                    if data.is_empty() && produced != output.len() as u64 {
                        break;
                    }
                    if z.total_in() == before && produced == 0 {
                        return Ok(false);
                    }
                }
                pos += count as u64;
            }
        }
        pos = end + 4;
    }
    Ok(done && z.total_out() == expected)
}

pub(super) fn stored(
    s: &mut Search<'_>,
    data: u64,
    end: u64,
    crc: u32,
    skip: i64,
    size: u64,
    expansion: u64,
) -> io::Result<()> {
    Record {
        kind: Kind::Stored {
            crc,
            skip,
            size,
            expansion,
        },
        start: data,
        data,
        end,
    }
    .search(s)
}
