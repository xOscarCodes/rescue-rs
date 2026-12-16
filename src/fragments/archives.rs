//! Recover checksum-protected payloads only. A ZIP central directory
//! supplies the physical displacement independently of its member CRCs.
use super::*;

fn le16(bytes: &[u8]) -> u64 {
    u16::from_le_bytes(bytes[..2].try_into().unwrap()).into()
}
fn le32(bytes: &[u8]) -> u64 {
    u32::from_le_bytes(bytes[..4].try_into().unwrap()).into()
}

struct Stream {
    end: u64,
    crc: u32,
    expanded: u64,
}

// On an invalid stream, retain the last compressed input position. Charge
// inflated bytes separately, including the work done by incorrect guesses.
fn inflate(
    s: &Search<'_>,
    v: &View<'_>,
    start: u64,
    end: u64,
) -> io::Result<(Option<Stream>, u64)> {
    let mut z = flate2::Decompress::new(false);
    let mut crc = crc32fast::Hasher::new();
    let mut input = [0; 2048];
    let mut output = [0; 16384];
    let mut data = &input[..0];
    loop {
        let (before, out) = (z.total_in(), z.total_out());
        let pos = start + before;
        if data.is_empty() && pos < end {
            let n = (end - pos).min(input.len() as u64) as usize;
            v.read_at(pos, &mut input[..n])?;
            data = &input[..n];
        }
        let status = z.decompress(data, &mut output, flate2::FlushDecompress::None);
        let n = z.total_out() - out;
        s.spend(n)?;
        crc.update(&output[..n as usize]);
        let stop = start + z.total_in();
        match status {
            Ok(flate2::Status::StreamEnd) => {
                return Ok((
                    Some(Stream {
                        end: stop,
                        expanded: z.total_out(),
                        crc: crc.finalize(),
                    }),
                    stop,
                ));
            }
            Err(_) => return Ok((None, pos + data.len() as u64)),
            _ if stop == pos && n == 0 => return Ok((None, stop)),
            _ => data = &data[(stop - pos) as usize..],
        }
    }
}

fn gzip_start(s: &Search<'_>) -> io::Result<Option<u64>> {
    let flags = read::<10>(&s.image, 0)?[3];
    if flags & 0xe0 != 0 {
        return Ok(None);
    }
    let mut pos = 10;
    if flags & 4 != 0 {
        pos += 2 + le16(&read::<2>(&s.image, pos)?);
    }
    let mut buf = [0; 256];
    for flag in [8, 16] {
        if flags & flag == 0 {
            continue;
        }
        let start = pos;
        loop {
            if pos - start >= 65536 || pos >= s.max.min(s.image.len()) {
                return Ok(None);
            }
            let n = (s.max.min(s.image.len()) - pos).min(buf.len() as u64) as usize;
            s.image.read_at(pos, &mut buf[..n])?;
            if let Some(i) = memchr::memchr(0, &buf[..n]) {
                pos += i as u64 + 1;
                break;
            }
            pos += n as u64;
        }
    }
    if flags & 2 != 0 {
        pos += 2;
    }
    Ok((pos + 8 < s.max).then_some(pos))
}

fn stored_len(v: &View<'_>, start: u64) -> io::Result<Option<u64>> {
    let h = read::<5>(v, start)?;
    let n = le16(&h[1..]);
    Ok((h[0] & 7 == 1 && n + le16(&h[3..]) == 65535).then_some(n))
}

fn boundaries(block: u64, start: u64, stop: u64, count: u64) -> impl Iterator<Item = u64> {
    let last = stop / block;
    let first = start.div_ceil(block).max(last.saturating_sub(count - 1));
    (first..=last).rev().map(move |i| i * block)
}

pub(super) fn gzip(s: &mut Search<'_>) -> io::Result<()> {
    let Some(start) = gzip_start(s)? else {
        return Ok(());
    };
    // An incompressible file often consists of one DEFLATE stored
    // block. No decoder error localizes such a split, but LEN/NLEN and
    // ISIZE identify candidate trailer positions for the CRC search.
    if let Some(n) = stored_len(&s.image, start)? {
        let data = start + 5;
        let end = data + n;
        let size = end + 8;
        if size <= s.max && data.div_ceil(s.block) == start.div_ceil(s.block) {
            // A backward jump must place the entire trailer before the header.
            let (header, block) = (s.header, s.block);
            let forward = s.skips(size - 1).map(|n| (n as i64, header + end + n));
            let earlier = (size.div_ceil(s.block).max(2)..=MAX_GAP_BLOCKS).filter_map(|i| {
                let n = i * block;
                Some((-(n as i64), header.checked_sub(n - end)?))
            });
            for (skip, at) in forward.chain(earlier) {
                let trailer = read::<8>(&s.source, at)?;
                if le32(&trailer[4..]) == n {
                    pages::stored(s, data, end, le32(&trailer) as u32, skip, size, n)?;
                    if s.ambiguous {
                        return Ok(());
                    }
                }
            }
            // A join strictly inside the trailer is outside the CRC region.
            for split in boundaries(s.block, end + 1, (size - 1).min(s.image.len()), 1) {
                for skip in s.jumps(split) {
                    let v = s.mapped(Gap { split, skip })?;
                    s.spend(n)?;
                    s.validate(&v, Some(size))?;
                    if s.ambiguous {
                        return Ok(());
                    }
                }
            }
            return Ok(());
        }
    }
    let (stream, frontier) = inflate(s, &s.image, start, s.max.min(s.image.len()))?;
    let cost = frontier + 2048 + stream.as_ref().map_or(frontier, |a| a.expanded);
    let count = (CANDIDATE_WORK / (cost * MAX_GAP_BLOCKS)).clamp(8, 64);
    let stop = (frontier + 7).min(s.max - 1).min(s.image.len());
    for split in boundaries(s.block, start, stop, count) {
        for skip in s.jumps(split) {
            let v = s.mapped(Gap { split, skip })?;
            let (Some(stream), _) = inflate(s, &v, start, v.len())? else {
                continue;
            };
            let size = stream.end + 8;
            if size <= split || size > v.len() {
                continue;
            }
            let trailer = read::<8>(&v, stream.end)?;
            if le32(&trailer) == u64::from(stream.crc) && le32(&trailer[4..]) == stream.expanded {
                s.spend(stream.expanded)?;
                s.validate(&v, Some(size))?;
                if s.ambiguous {
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}

struct Member {
    start: u64,
    end: u64,
    crc: u32,
    expanded: u64,
    deflate: bool,
}

fn directory(s: &mut Search<'_>, pos: u64) -> io::Result<()> {
    let e = read::<22>(&s.source, pos)?;
    let count = le16(&e[10..]);
    let length = le32(&e[12..]);
    let start = le32(&e[16..]);
    let logical = start + length;
    let size = logical + 22 + le16(&e[20..]);
    let boundary = if pos < s.header {
        s.header
    } else {
        s.source.len()
    };
    if length > pos
        || size > s.max
        || size - logical > boundary - pos
        || count == 0
        || length < count * 46
        || start < 31
        || e[4..8] != [0; 4]
        || count != le16(&e[8..])
    {
        return Ok(());
    }
    let displacement = i128::from(pos) - i128::from(s.header) - i128::from(logical);
    if (pos >= s.header && displacement <= 0)
        || displacement.unsigned_abs() > u128::from(MAX_GAP_BLOCKS * s.block)
        || displacement % i128::from(s.block) != 0
    {
        return Ok(());
    }
    let skip = displacement as i64;
    let mut members = Vec::new();
    let mut cursor = pos - length;
    let mut expansion = 0;
    for _ in 0..count {
        if pos - cursor < 46 {
            return Ok(());
        }
        let h = read::<46>(&s.source, cursor)?;
        let method = le16(&h[10..]);
        let compressed = le32(&h[20..]);
        let expanded = le32(&h[24..]);
        let off = le32(&h[42..]);
        let name = le16(&h[28..]);
        if &h[..4] != b"PK\x01\x02"
            || le16(&h[8..]) & 1 != 0
            || !matches!(method, 0 | 8)
            || off + 30 + name + compressed > start
            || (method == 0 && compressed != expanded)
        {
            return Ok(());
        }
        if method == 8 {
            expansion += expanded;
        }
        let next = 46 + name + le16(&h[30..]) + le16(&h[32..]);
        if next > pos - cursor {
            return Ok(());
        }
        cursor += next;
        // A payload join requires this member's local header to survive
        // at its original offset. Other local headers may have moved.
        if off + 30 > s.image.len() {
            continue;
        }
        let local = read::<30>(&s.image, off)?;
        if &local[..4] != b"PK\x03\x04" || local[6..10] != h[8..12] || le16(&local[26..]) != name {
            continue;
        }
        let data = off + 30 + name + le16(&local[28..]);
        if compressed == 0 || data + compressed > start || data > s.image.len() {
            continue;
        }
        members.push(Member {
            start: data,
            end: data + compressed,
            crc: le32(&h[16..]) as u32,
            expanded,
            deflate: method == 8,
        });
    }
    if cursor != pos {
        return Ok(());
    }
    // Ensure the ordinary ZIP probe verifies every deflated member CRC.
    if expansion > CANDIDATE_WORK {
        return limited();
    }
    for m in members {
        if !m.deflate {
            pages::stored(s, m.start, m.end, m.crc, skip, size, expansion)?;
        } else if m.end - m.start == m.expanded + 5
            && m.start.div_ceil(s.block) == (m.start + 5).div_ceil(s.block)
            && m.start + 5 <= s.image.len()
            && stored_len(&s.image, m.start)? == Some(m.expanded)
        {
            pages::stored(s, m.start + 5, m.end, m.crc, skip, size, expansion)?;
        } else {
            let (_, frontier) = inflate(s, &s.image, m.start, m.end.min(s.image.len()))?;
            let count = (CANDIDATE_WORK / (m.expanded + m.end - m.start + 2048)).clamp(8, 256);
            for split in boundaries(s.block, m.start, frontier, count) {
                if (s.header + split).checked_add_signed(skip).is_none() {
                    continue;
                }
                let v = s.mapped(Gap { split, skip })?;
                if let (Some(stream), _) = inflate(s, &v, m.start, m.end)?
                    && stream.end == m.end
                    && stream.crc == m.crc
                    && stream.expanded == m.expanded
                {
                    s.spend(expansion)?;
                    s.validate(&v, Some(size))?;
                    if s.ambiguous {
                        break;
                    }
                }
            }
        }
        if s.ambiguous {
            break;
        }
    }
    Ok(())
}

pub(super) fn zip(s: &mut Search<'_>) -> io::Result<()> {
    let head = read::<30>(&s.image, 0)?;
    if le16(&head[26..]) == 0 || le16(&head[4..]) > 100 || le16(&head[6..]) & 1 != 0 {
        return Ok(());
    }
    let radius = MAX_GAP_BLOCKS * s.block;
    let forward = s.header.saturating_add(30 + s.block)
        ..s.header + s.image.len().min(s.max.min(16 << 20) + radius);
    let earlier = s.header.saturating_sub(radius - s.block)..s.header;
    let mut buf = [0; 16384];
    for range in [forward, earlier] {
        let mut pos = range.start;
        while range.end.saturating_sub(pos) >= 22 {
            let n = (range.end - pos).min(buf.len() as u64) as usize;
            s.source.read_at(pos, &mut buf[..n])?;
            for i in memchr::memmem::find_iter(&buf[..n], b"PK\x05\x06") {
                let at = pos + i as u64;
                if range.end - at < 22 {
                    break;
                }
                s.spend(1024)?;
                directory(s, at)?;
                if s.ambiguous {
                    return Ok(());
                }
            }
            pos += n as u64 - 3;
        }
    }
    Ok(())
}

/// The second pass handles single-member archives with surviving headers.
/// For ZIP the local header must also supply the member's bounds.
pub(super) fn window(s: &Search<'_>) -> io::Result<Option<chain::Window>> {
    use chain::{Check, Trailer, Window};
    if s.key == "gz" {
        let Some(start) = gzip_start(s)? else {
            return Ok(None);
        };
        if start + 5 > s.block {
            return Ok(None);
        }
        if let Some(n) = stored_len(&s.image, start)? {
            let data = start + 5;
            let end = data + n;
            return Ok((end + 8 <= s.max).then_some(Window {
                lo: start,
                hi: end + 8,
                check: Some(Check {
                    start: data,
                    data,
                    end,
                    crc: Trailer::Gzip(n),
                }),
            }));
        }
        return Ok(Some(Window::without_crc(
            start,
            s.max.min(24 * s.block + 1),
        )));
    }

    let local = read::<30>(&s.image, 0)?;
    let method = le16(&local[8..]);
    let start = 30 + le16(&local[26..]) + le16(&local[28..]);
    let end = start + le32(&local[18..]);
    let expanded = le32(&local[22..]);
    if &local[..4] != b"PK\x03\x04"
        || le16(&local[6..]) & 9 != 0
        || !matches!(method, 0 | 8)
        || start > s.block
        || end + 69 > s.max
        || expanded > CANDIDATE_WORK
    {
        return Ok(None);
    }
    let stored = if method == 0 {
        (end == start + expanded).then_some(start)
    } else {
        (end == start + expanded + 5
            && start + 5 <= s.block
            && stored_len(&s.image, start)? == Some(expanded))
        .then_some(start + 5)
    };
    Ok(Some(Window {
        lo: start,
        hi: end + 1,
        check: stored.map(|data| Check {
            start: data,
            data,
            end,
            crc: Trailer::Known(le32(&local[14..]) as u32),
        }),
    }))
}

/// A bad DEFLATE stream cannot be fixed by skipping a block beyond the
/// failing input or its trailer. The unmapped view only locates the fault.
pub(super) fn gzip_frontier(s: &mut Search<'_>, v: &View<'_>, start: u64) -> io::Result<u64> {
    let (stream, stop) = inflate(s, v, start, v.len().min(s.max))?;
    if let Some(stream) = stream
        && !v.runs().is_empty()
        && stream.end + 8 <= v.len()
    {
        let trailer = read::<8>(v, stream.end)?;
        if le32(&trailer) == u64::from(stream.crc) && le32(&trailer[4..]) == stream.expanded {
            s.spend(stream.expanded)?;
            s.validate(v, Some(stream.end + 8))?;
        }
    }
    Ok(stop + 8)
}

pub(super) fn validate(s: &mut Search<'_>, v: &View<'_>, w: &chain::Window) -> io::Result<()> {
    if s.key == "gz" {
        gzip_frontier(s, v, w.lo)?;
    } else {
        let end = w.hi - 1;
        if end + 46 + 22 > v.len() {
            return Ok(());
        }
        let h = read::<46>(v, end)?;
        let local = read::<30>(v, 0)?;
        if &h[..4] != b"PK\x01\x02" || h[8..12] != local[6..10] || h[16..28] != local[14..26] {
            return Ok(());
        }
        let next = end + 46 + le16(&h[28..]) + le16(&h[30..]) + le16(&h[32..]);
        if next + 22 > v.len() {
            return Ok(());
        }
        let e = read::<22>(v, next)?;
        if &e[..4] == b"PK\x05\x06" && le16(&e[10..]) == 1 {
            s.spend(le32(&h[24..]))?;
            s.validate(v, Some(next + 22 + le16(&e[20..])))?;
        }
    }
    Ok(())
}
