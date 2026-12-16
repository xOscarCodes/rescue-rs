//! Conservative camera subsets. Require independent corroboration of the
//! final byte count. A vendor header alone gives no payload boundary.
use super::*;

// Only accept RED2 if the same file actually has REDV atoms, a matching
// big-endian RDVO offset table and a conventional 56-byte RED trailer.
pub(super) fn red(v: &View<'_>) -> End {
    let h = read::<12>(v, 0)?;
    let mut p = be32(&h);
    require!(&h[4..8] == b"RED2" && &h[10..] == b"R2" && p >= 12);
    let mut video = Vec::new();
    let mut index = 0;
    for _ in 0..1_000_000 {
        let atom = read::<8>(v, p)?;
        let len = be32(&atom);
        require!(len >= 8 && p + len <= v.len().min(u32::MAX as u64));
        match &atom[4..] {
            b"REDV" => {
                require!(index == 0 && len > 8);
                video.push(p);
            }
            b"RDVO" => {
                require!(index == 0 && !video.is_empty() && len == 8 + video.len() as u64 * 4);
                index = p;
                for (i, &offset) in video.iter().enumerate() {
                    require!(be32(&read::<4>(v, p + 8 + i as u64 * 4)?) == offset);
                }
            }
            b"RPAD" | b"REDA" | b"RDVS" | b"RDAO" | b"RDAS" => {}
            b"REOB" | b"REOF" | b"REOS" => {
                require!(len == 56 && index != 0);
                let footer = read::<20>(v, p + 8)?;
                require!(be32(&footer) == index && be32(&footer[16..]) == video.len() as u64);
                return Ok(Some(p + len));
            }
            _ => return Ok(None),
        }
        p += len;
    }
    Ok(None)
}

// One strip in one little-endian IFD, with all metadata before the strip.
// Vendor-specific raw offsets and extra planes make a generic maximum of
// the TIFF offsets unreliable, especially for RW2 files.
pub(super) fn raw(v: &View<'_>, key: &str) -> End {
    let h = read::<8>(v, 0)?;
    let pana = key == "rw2";
    let dimensions = if pana {
        require!(&h[..4] == b"IIU\0");
        [2, 3, 10, 11, 8]
    } else {
        require!(&h[..4] == b"IIRS");
        [256, 257, 258, 259, 277]
    };
    let dir = le32(&h[4..]);
    require!((8..=65536).contains(&dir));
    let count = le16(&read::<2>(v, dir)?);
    require!((8..=4096).contains(&count));
    let mut meta_end = dir + 6 + count * 12;
    require!(read::<4>(v, meta_end - 4)? == [0; 4]);
    let mut fields = [None; 8];
    let mut previous = 0;
    for i in 0..count {
        let item = read::<12>(v, dir + 2 + i * 12)?;
        let tag = le16(&item);
        let kind = le16(&item[2..]);
        let n = le32(&item[4..]);
        let addr = le32(&item[8..]);
        require!(n > 0 && tag > previous);
        previous = tag;
        let slot = match tag {
            273 => Some(5),
            278 => Some(6),
            279 => Some(7),
            _ => dimensions.iter().position(|&t| t == tag),
        };
        if let Some(k) = slot {
            require!(n == 1 && matches!(kind, 3 | 4));
            fields[k] = Some(if kind == 3 { le16(&item[8..]) } else { addr });
        } else {
            // Only simple ancillary tags. Decline new offsets, IFD links
            // and proprietary references to separate sensor data.
            require!(
                matches!(tag, 262 | 270..=272 | 274 | 282..=284 | 296 | 305 | 306 | 315)
                    || pana && matches!(tag, 1 | 4..=7 | 9 | 12..=46)
            );
            let unit = match kind {
                1 | 2 | 7 => 1,
                3 => 2,
                4 => 4,
                5 => 8,
                _ => return Ok(None),
            };
            if n * unit > 4 {
                require!(addr >= dir + 6 + count * 12);
                meta_end = meta_end.max(addr + n * unit);
            }
        }
    }
    let [
        Some(width),
        Some(height),
        Some(bits),
        Some(codec),
        Some(1),
        Some(start),
        Some(rows),
        Some(bytes),
    ] = fields
    else {
        return Ok(None);
    };
    require!(
        (1..=65536).contains(&width)
            && (1..=65536).contains(&height)
            && rows == height
            && start >= meta_end
    );
    let row_bytes = match (pana, codec, bits) {
        (false, 1, 10 | 12 | 14 | 16) => (width * bits).div_ceil(8),
        // Panasonic RAW 1 with 14 samples per 16-byte group. Many
        // cameras report a *decoded* byte count. Never accept that.
        (true, 34316, 12) if width.is_multiple_of(14) => width / 14 * 16,
        _ => return Ok(None),
    };
    require!(bytes == height * row_bytes && start + bytes <= v.len());
    Ok(Some(start + bytes))
}
