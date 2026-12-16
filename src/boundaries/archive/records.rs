use super::*;
use sha2::{Digest, Sha256};

// KDBX 4 leaves its outer header and block lengths in the clear.
// Validate the public header hash. All keyed tags and payloads stay opaque.
pub(super) fn kdbx(v: &View<'_>) -> Probe {
    let h = read::<12>(v, 0)?;
    require!(&h[..8] == b"\x03\xd9\xa2\x9a\x67\xfb\x4b\xb5" && le16(&h[10..]) == 4);
    let mut pos = 12;
    let mut seen = 0u16;
    loop {
        let field = read::<5>(v, pos)?;
        let id = field[0];
        let len = le32(&field[1..]);
        pos += 5;
        require!(pos + len <= (1 << 20));
        match id {
            0 => {
                require!(len == 4 && read::<4>(v, pos)? == *b"\r\n\r\n");
                pos += 4;
                break;
            }
            1 | 12 => {}
            2 => require!(len == 16),
            3 => require!(len == 4 && le32(&read::<4>(v, pos)?) <= 1),
            4 => require!(len == 32),
            7 => require!(matches!(len, 12 | 16)),
            11 => require!(len >= 3),
            _ => return Ok(None),
        }
        require!(seen & (1 << id) == 0);
        seen |= 1 << id;
        pos += len;
    }
    const REQUIRED: u16 = (1 << 2) | (1 << 3) | (1 << 4) | (1 << 7) | (1 << 11);
    require!(seen & REQUIRED == REQUIRED);
    let mut hash = Sha256::new();
    io::copy(&mut v.suffix(0)?.take(pos), &mut hash)?;
    require!(read::<32>(v, pos)? == <[u8; 32]>::from(hash.finalize()));
    pos += 64;
    for i in 0..1_000_000 {
        let n = le32(&read::<4>(v, pos + 32)?);
        pos += 36;
        if n == 0 {
            return Ok((i > 0).then_some(pos));
        }
        require!(n <= 64 << 20);
        pos += n;
    }
    Ok(None)
}

// The baseline parser searches the first 16 MiB. Resume with overlap,
// checking *all* offset table entries for a matching large-file trailer.
pub(super) fn plist(v: &View<'_>) -> Probe {
    require!(&read::<8>(v, 0)? == b"bplist00");
    let mut pos = (16 << 20) - 31;
    let limit = v.len().min(128 << 20);
    let mut buf = [0; 65536];
    let mut budget = 8 << 20;
    while pos + 32 <= limit {
        let n = (limit - pos).min(buf.len() as u64) as usize;
        v.read_at(pos, &mut buf[..n])?;
        // Beyond 16 MiB, a two-byte offset is still possible for a
        // single large data object followed by its table.
        for (i, t) in buf[..n].windows(32).enumerate() {
            if !matches!(t[6], 1 | 2 | 4 | 8) || !matches!(t[7], 1 | 2 | 4 | 8) || t[..5] != [0; 5]
            {
                continue;
            }
            let width = u64::from(t[6]);
            let count = be64(&t[8..]);
            let top = be64(&t[16..]);
            let table = be64(&t[24..]);
            let at = pos + i as u64;
            if count > 1_000_000
                || top >= count
                || table < 9
                || count > table - 8
                || table > at
                || count * width != at - table
            {
                continue;
            }
            require!(count * width <= budget);
            budget -= count * width;
            let mut offsets = vec![0; (count * width) as usize];
            v.read_at(table, &mut offsets)?;
            let mut first = false;
            if offsets.chunks_exact(width as usize).all(|s| {
                let off = s.iter().fold(0u64, |a, &b| (a << 8) | u64::from(b));
                first |= off == 8;
                (8..table).contains(&off)
            }) && first
            {
                return Ok(Some(at + 32));
            }
        }
        pos += n as u64 - 31;
    }
    Ok(None)
}

// Impulse Tracker 2.x. The parapointer arrays and message point into the
// module, and the sample data can follow all the pattern records.
pub(super) fn tracker(v: &View<'_>) -> Probe {
    let h = read::<192>(v, 0)?;
    require!(&h[..4] == b"IMPM" && (0x200..0x300).contains(&le16(&h[42..])));
    let orders = le16(&h[32..]);
    let instruments = le16(&h[34..]);
    let samples = le16(&h[36..]);
    let patterns = le16(&h[38..]);
    require!(
        (1..=256).contains(&orders)
            && instruments <= 255
            && samples <= 255
            && (1..=240).contains(&patterns)
    );
    let ptr = 192 + orders;
    let total = instruments + samples + patterns;
    let base = ptr + total * 4;
    let mut end = base;
    let mut order = vec![0; orders as usize];
    v.read_at(192, &mut order)?;
    require!(order.iter().all(|&p| p >= 254 || u64::from(p) < patterns));
    if le16(&h[46..]) & 1 != 0 {
        let start = le32(&h[56..]);
        require!(start >= base);
        end = end.max(start + le16(&h[54..]));
    }
    let mut blocks = 0;
    for i in 0..total {
        let off = le32(&read::<4>(v, ptr + 4 * i)?);
        if off == 0 {
            continue;
        }
        require!(off >= base);
        let stop = if i < instruments {
            require!(&read::<4>(v, off)? == b"IMPI");
            off + 554
        } else if i < instruments + samples {
            let s = read::<80>(v, off)?;
            require!(&s[..4] == b"IMPS" && s[46] & 0xf0 == 0);
            end = end.max(off + 80);
            let flags = s[18];
            let len = le32(&s[48..]);
            if len == 0 {
                continue;
            }
            let mut pos = le32(&s[72..]);
            require!(flags & 1 != 0 && pos >= base);
            let width = if flags & 2 != 0 { 2 } else { 1 };
            let channels = if flags & 4 != 0 { 2 } else { 1 };
            if flags & 8 == 0 {
                pos + len * width * channels
            } else {
                // Each channel has independently length-prefixed chunks,
                // representing up to 32 KiB of unpacked samples apiece.
                let n = len.div_ceil(32768 / width) * channels;
                blocks += n;
                require!(blocks <= 65536);
                for _ in 0..n {
                    let bytes = le16(&read::<2>(v, pos)?);
                    require!(bytes != 0);
                    pos += 2 + bytes;
                }
                pos
            }
        } else {
            let p = read::<8>(v, off)?;
            require!(le16(&p) > 0 && (1..=1024).contains(&le16(&p[2..])) && p[4..] == [0; 4]);
            off + 8 + le16(&p)
        };
        end = end.max(stop);
    }
    Ok((end > base).then_some(end))
}
