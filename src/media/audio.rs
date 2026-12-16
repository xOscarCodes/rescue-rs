use super::*;

// ISO/IEC 11172-3 and 13818-3, Layer III only. Return a stable stream
// identifier (version, sample rate) and the padded frame length.
// A zero length denotes a free-format header, whose spacing must be inferred.
fn layer3(h: &[u8]) -> Option<(u64, u64)> {
    if h[0] != 255 || h[1] & 0xe6 != 0xe2 || h[3] & 3 == 2 {
        return None;
    }
    let divisor = match h[1] >> 3 & 3 {
        0 => 4,
        2 => 2,
        3 => 1,
        _ => return None,
    };
    let rate = [44100, 48000, 32000].get((h[2] >> 2 & 3) as usize)? / divisor;
    if h[2] >> 4 == 0 {
        return Some((rate, 0));
    }
    let rates = if divisor == 1 {
        [
            32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
        ]
    } else {
        [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160]
    };
    let kbps = rates.get(((h[2] >> 4) as usize).checked_sub(1)?)?;
    let factor = if divisor == 1 { 144000 } else { 72000 };
    Some((rate, factor * kbps / rate + u64::from(h[2] >> 1 & 1)))
}

// Return the padding of a compatible free-format header.
fn free_header(h: &[u8], rate: u64, mono: bool) -> Option<usize> {
    if layer3(h) != Some((rate, 0)) || (h[3] >> 6 == 3) != mono {
        return None;
    }
    Some(usize::from(h[2] >> 1 & 1))
}

// Header, optional CRC and Layer III side information.
fn overhead(h: &[u8]) -> usize {
    let side = match (h[1] & 0x18 == 0x18, h[3] >> 6 == 3) {
        (true, false) => 32,
        (false, true) => 9,
        _ => 17,
    };
    4 + 2 * usize::from(h[1] & 1 == 0) + side
}

// A single sync word in compressed data is weak evidence. Require two
// subsequent compatible headers at the same unpadded distance. Read one
// bounded window, even when many candidate sync words occur in a payload.
fn free_frames(v: &View<'_>, mut p: u64, first: &[u8], rate: u64) -> Probe {
    let mono = first[3] >> 6 == 3;
    let pad = usize::from(first[2] >> 1 & 1);
    // Up to 640 kbit/s. The largest window is at MPEG-2.5, 8 kHz.
    let factor = if rate >= 32000 { 144000 } else { 72000 };
    let max = (factor * 640 / rate) as usize;
    let mut buf = [0; 2 * (5760 + 1) + 4];
    let len = (v.len() - p).min((2 * (max + 1) + 4) as u64) as usize;
    let data = &mut buf[..len];
    v.read_at(p, data)?;
    let Some(base) = memchr::memchr_iter(255, &data[..len.min(max + pad + 1)]).find_map(|second| {
        if second < overhead(first) {
            return None;
        }
        let h = data.get(second..second + 4)?;
        let padding = free_header(h, rate, mono)?;
        let base = second - pad;
        let third = second + base + padding;
        let next = data.get(third..third + 4)?;
        let last_pad = free_header(next, rate, mono)?;
        (base + padding >= overhead(h) && base + last_pad >= overhead(next)).then_some(base)
    }) else {
        return Ok(None);
    };
    for _ in 0..4_000_000 {
        if v.len() - p < 4 {
            return tagged(v, "mp3", p);
        }
        let h = read::<4>(v, p)?;
        let Some(pad) = free_header(&h, rate, mono) else {
            return tagged(v, "mp3", p);
        };
        let size = base + pad;
        require!(size >= overhead(&h));
        if size as u64 > v.len() - p {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        p += size as u64;
    }
    Ok(None)
}

fn adts(h: &[u8]) -> Option<(u64, u64)> {
    let sampling = (h[2] >> 2) & 15;
    let size = (be24(&h[3..]) >> 5) & 8191;
    if h[0] != 255
        || h[1] & 0xf6 != 0xf0
        || sampling >= 13
        || size <= if h[1] & 1 == 0 { 9 } else { 7 }
    {
        return None;
    }
    Some((be24(&h[1..]) & 0x08fdc0, size))
}

pub(super) fn frames(v: &View<'_>, ext: &str) -> Probe {
    let mut p = 0;
    let adts_audio = ext == "aac";
    if !adts_audio && v.len() >= 3 && &read::<3>(v, 0)? == b"ID3" {
        let h = read::<10>(v, 0)?;
        require!((2..=4).contains(&h[3]) && h[4] != 255 && h[5] & (0xff >> h[3]) == 0);
        require!(h[6..].iter().all(|b| b & 128 == 0));
        p = 10 + h[6..].iter().fold(0_u64, |n, b| n * 128 + u64::from(*b));
        if h[5] & 16 != 0 {
            require!(&read::<3>(v, p)? == b"3DI");
            p += 10;
        }
        if p > v.len() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
    let minimum = if p == 0 { 3 } else { 2 };
    let mut stream = None;
    let mut count = 0;
    while p + 7 <= v.len() {
        require!(count < 4_000_000);
        let h = read::<7>(v, p)?;
        let Some((id, size)) = (if adts_audio { adts(&h) } else { layer3(&h) }) else {
            break;
        };
        if size == 0 && count == 0 {
            return free_frames(v, p, &h, id);
        }
        if size == 0 || stream.is_some_and(|s| s != id) {
            break;
        }
        stream = Some(id);
        count += 1;
        p += size;
        if p > v.len() {
            break;
        }
    }
    require!(count >= minimum);
    tagged(v, ext, p)
}

// Parse only tags with an explicit length or fixed width. APE sizes include
// the footer but exclude the optional 32-byte header.
fn tagged(v: &View<'_>, ext: &str, mut p: u64) -> Probe {
    if v.len().saturating_sub(p) >= 32 {
        let h = read::<32>(v, p)?;
        if &h[..8] == b"APETAGEX" && le32(&h[8..]) == 2000 && h[23] & 0xe0 == 0xa0 {
            let len = le32(&h[12..]);
            require!(len >= 32 && len <= u64::MAX - p - 32);
            p += 32 + len;
            let footer = read::<32>(v, p - 32)?;
            require!(footer[..20] == h[..20] && footer[23] & 0xe0 == 0x80);
        }
    }
    if v.len().saturating_sub(p) >= 128 && &read::<3>(v, p)? == b"TAG" {
        p += 128;
    }
    found(v, ext, p)
}

pub(super) fn amr(v: &View<'_>) -> Probe {
    let wide = read::<1>(v, 5)?[0] == b'-';
    let mut p = if wide { 9 } else { 6 };
    // The low two bits and high bit are reserved. Restrict recovery to
    // good speech and silence descriptors to avoid swallowing zero fill.
    let sizes: &[u64] = if wide {
        &[18, 24, 33, 37, 41, 47, 51, 59, 61, 6]
    } else {
        &[13, 14, 16, 18, 20, 21, 27, 32, 6]
    };
    let mut count = 0;
    while p < v.len() {
        require!(count < 4_000_000);
        let h = read::<1>(v, p)?[0];
        let Some(size) = sizes.get((h >> 3) as usize) else {
            break;
        };
        if h & 7 != 4 {
            break;
        }
        p += size;
        count += 1;
    }
    require!(count > 0);
    found(v, if wide { "awb" } else { "amr" }, p)
}

pub(super) fn ape(v: &View<'_>) -> Probe {
    let d = read::<52>(v, 0)?;
    let desc = le32(&d[8..]);
    let hdr = le32(&d[12..]);
    let seek = le32(&d[16..]);
    let data = le64(&d[24..]);
    require!(
        (3980..=5000).contains(&le16(&d[4..]))
            && desc >= 52
            && hdr >= 24
            && data > 0
            && data <= i64::MAX as u64
    );
    let h = read::<24>(v, desc)?;
    require!(matches!(le16(&h), 1000 | 2000 | 3000 | 4000 | 5000));
    require!(
        le32(&h[8..]) > 0
            && le32(&h[8..]) <= le32(&h[4..])
            && le32(&h[12..]) > 0
            && 4 * le32(&h[12..]) <= seek
    );
    require!(
        matches!(le16(&h[16..]), 8 | 16 | 24 | 32)
            && (1..=32).contains(&le16(&h[18..]))
            && le32(&h[20..]) > 0
    );
    tagged(
        v,
        "ape",
        desc + hdr + seek + le32(&d[20..]) + data + le32(&d[32..]),
    )
}

pub(super) fn wavpack(v: &View<'_>) -> Probe {
    let mut p = 0;
    let mut samples = 0;
    let mut total = 0;
    let mut channels = None;
    for _ in 0..1_000_000 {
        let h = read::<32>(v, p)?;
        let len = le32(&h[4..]) + 8;
        let n = le32(&h[20..]);
        let flags = le32(&h[24..]);
        require!(
            &h[..4] == b"wvpk"
                && (0x402..=0x410).contains(&le16(&h[8..]))
                && len > 32
                && len.is_multiple_of(2)
        );
        if p == 0 {
            total = le32(&h[12..]);
            require!((1..u32::MAX as u64).contains(&total));
        }
        require!(le32(&h[16..]) == samples && n > 0 && samples + n <= total);
        require!((flags & 0x800 != 0) == channels.is_none() && channels.is_none_or(|s| s == n));
        p += len;
        channels = Some(n);
        if flags & 0x1000 != 0 {
            samples += n;
            channels = None;
            if samples == total {
                return tagged(v, "wv", p);
            }
        }
    }
    Ok(None)
}

pub(super) fn caf(v: &View<'_>) -> Probe {
    let h = read::<44>(v, 8)?;
    require!(&h[..4] == b"desc" && be64(&h[4..]) == 32);
    let rate = f64::from_bits(be64(&h[12..]));
    require!((1.0..=1_536_000.0).contains(&rate) && (1..=4096).contains(&be32(&h[36..])));
    let mut p = 52;
    let mut data = false;
    for _ in 0..65_536 {
        if data && v.len().saturating_sub(p) < 12 {
            return found(v, "caf", p);
        }
        let h = read::<12>(v, p)?;
        let size = be64(&h[4..]);
        match &h[..4] {
            b"data" => {
                require!(!data && size > 4);
                data = true;
            }
            b"pakt" => require!(size >= 24),
            b"free" | b"chan" | b"kuki" | b"ovvw" | b"peak" | b"edit" | b"mark" | b"regn"
            | b"inst" | b"midi" | b"umid" | b"info" | b"uuid" | b"strg" | b"id3 " => {}
            _ if data => return found(v, "caf", p),
            _ => return Ok(None),
        }
        require!(size <= i64::MAX as u64 && size <= u64::MAX - p - 12);
        p += 12 + size;
        if p > v.len() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
    Ok(None)
}
