use super::*;

// Scan bounded, overlapping windows. Each position with at least 'width'
// available bytes occurs in exactly one chunk's search interval.
pub(super) fn search(
    v: &View<'_>,
    mut pos: u64,
    limit: u64,
    width: usize,
    mut find: impl FnMut(u64, &[u8]) -> Result<Option<u64>>,
) -> Result<Option<u64>> {
    let mut data = vec![0u8; 64 << 10];
    let end = limit.min(v.len());
    while pos + width as u64 <= end {
        let n = (end - pos).min(data.len() as u64) as usize;
        v.read_at(pos, &mut data[..n])?;
        if let Some(size) = find(pos, &data[..n])? {
            return Ok(Some(size));
        }
        pos += (n - width + 1) as u64;
    }
    Ok(None)
}

pub(super) fn bzip(v: &View<'_>) -> Result<u64> {
    const BLOCK: u64 = 0x314159265359;
    const EOS: u64 = 0x177245385090;
    let h = read::<14>(v, 0)?;
    require(matches!(h[3], b'1'..=b'9'))?;
    if h[4..10] == EOS.to_be_bytes()[2..] {
        require(be32(&h[10..]) == 0)?;
        return Ok(14);
    }
    require(&h[4..10] == b"1AY&SY")?;
    let mut crc = be32(&h[10..]) as u32;
    // A single BWT block encodes at most 100,000 * level symbols.
    // Even 20-bit codes plus Huffman tables fit comfortably in this bound.
    let max_span = u64::from(h[3] - b'0') * 300_000 + 64 * 1024;
    let mut last = 4u64;
    // The marker may straddle a byte. Index its second byte first.
    let mut aligns = [0u8; 256];
    for shift in 0..8 {
        for magic in [BLOCK, EOS] {
            aligns[((magic >> (32 + shift)) & 255) as usize] |= 1 << shift;
        }
    }
    let size = search(v, 14, 1 << 30, 10, |base, b| {
        require(base - last <= max_span)?;
        for (i, w) in b.windows(10).enumerate() {
            let mask = aligns[w[1] as usize];
            if mask == 0 {
                continue;
            }
            let top = be64(w);
            for shift in 0..8 {
                if mask & (1 << shift) == 0 {
                    continue;
                }
                let marker = (top >> (16 - shift)) & 0xffff_ffff_ffff;
                if !matches!(marker, BLOCK | EOS) {
                    continue;
                }
                let mut bits = be32(&w[6..]) << shift;
                let mut end = base + i as u64 + 10;
                if shift > 0 {
                    bits |= (read::<1>(v, end)?[0] as u64) >> (8 - shift);
                    end += 1;
                }
                if marker == EOS {
                    require(crc == bits as u32)?;
                    return Ok(Some(end));
                }
                last = base + i as u64;
                crc = crc.rotate_left(1) ^ bits as u32;
            }
        }
        Ok(None)
    })?;
    size.ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof).into())
}

fn lzip_header(h: [u8; 7]) -> bool {
    let exponent = h[5] & 31;
    h.starts_with(b"LZIP\x01")
        && (12..=29).contains(&exponent)
        && (exponent > 12 || h[5] == 12)
        && h[6] == 0
}

pub(super) fn lzip(v: &View<'_>) -> Result<Extent> {
    require(lzip_header(read(v, 0)?))?;
    within(v, 36)?;
    // The stored member size is relative to each LZIP header, including
    // in concatenated archives. Keep one bounded pass across all members.
    let limit = v.len().min(256 << 20);
    let mut start = 0;
    search(v, 28, limit, 8, |base, b| {
        for i in memchr::memchr_iter(0, &b[7..]) {
            let end = base + i as u64 + 8;
            let length = end - start;
            if length >= 36 && le64(&b[i..]) == length {
                let raw = le64(&read::<8>(v, end - 16)?);
                if raw <= length * 1024 {
                    start = end;
                    if end + 36 > limit || !lzip_header(read(v, end)?) {
                        return Ok(Some(end));
                    }
                }
            }
        }
        Ok(None)
    })?;
    if start > 0 {
        structural("lz", v, start)
    } else {
        estimate("lz", v, 36)
    }
}

pub(super) fn lha(v: &View<'_>) -> Result<u64> {
    let mut pos = 0;
    for _ in 0..65536 {
        if pos != 0 && (pos == v.len() || read::<1>(v, pos)?[0] == 0) {
            return Ok(pos + u64::from(pos != v.len()));
        }
        let h = read::<22>(v, pos)?;
        require(&h[2..4] == b"-l" && h[6] == b'-')?;
        let size = match h[20] {
            0 | 1 => {
                let n = h[0] as u64;
                let name = h[21] as u64;
                if h[20] == 0 {
                    require(n == 22 + name)?;
                } else {
                    require(h[19] == 0x20 && n >= 25 + name)?;
                }
                let mut body = [0u8; 255];
                v.read_at(pos + 2, &mut body[..n as usize])?;
                require(body.iter().fold(0u8, |a, b| a.wrapping_add(*b)) == h[1])?;
                n + 2
            }
            2 => {
                let n = le16(&h);
                require(n >= 26)?;
                n
            }
            _ => return Err(Failure::Reject),
        };
        pos += size + le32(&h[7..]);
        within(v, pos)?;
    }
    Err(Failure::Reject)
}

pub(super) fn lzop(v: &View<'_>) -> Result<u64> {
    let h = read::<21>(v, 0)?;
    let version = be16(&h[9..]);
    require(version >= 0x0900 && matches!(h[15], 1..=3))?;
    let modern = version >= 0x0940;
    let p = if modern { 17 } else { 16 };
    let flags = be32(&h[p..]);
    let mut pos = p as u64 + 4;
    if flags & 0x800 != 0 {
        pos += 4;
    } // filter
    pos += if modern { 12 } else { 8 }; // mode, mtime, high mtime
    pos += 1 + read::<1>(v, pos)?[0] as u64;
    let mut bytes = vec![0; (pos - 9) as usize];
    v.read_at(9, &mut bytes)?;
    let expected = be32(&read::<4>(v, pos)?);
    let sum = if flags & 0x1000 != 0 {
        crc32fast::hash(&bytes) as u64
    } else {
        let (mut a, mut b) = (1u64, 0u64);
        for byte in bytes {
            a = (a + byte as u64) % 65521;
            b = (a + b) % 65521;
        }
        (b << 16) | a
    };
    require(expected == sum)?;
    pos += 4;
    if flags & 0x40 != 0 {
        pos += 8 + be32(&read::<4>(v, pos)?);
    }
    for _ in 0..1_000_000 {
        let raw = be32(&read::<4>(v, pos)?);
        if raw == 0 {
            return Ok(pos + 4);
        }
        let compressed = be32(&read::<4>(v, pos + 4)?);
        require(raw <= 64 << 20 && (1..=raw).contains(&compressed))?;
        pos += 8 + compressed + 4 * (flags & 0x101).count_ones() as u64;
        if compressed < raw {
            pos += 4 * (flags & 0x202).count_ones() as u64;
        }
    }
    Err(Failure::Reject)
}
