use super::*;

/// PhotoRec permits certain leading atoms before the identifying atom.
/// Once identified, reuse the existing parsers for the full chain.
pub(super) fn mov(v: &View<'_>) -> Probe {
    let mut pos = 0;
    while pos < 65536 && pos + 8 <= v.len() {
        let n = u32::from_be_bytes(read(v, pos)?);
        let kind = read::<4>(v, pos + 4)?;
        let (len, head) = if n == 1 {
            require!(pos + 16 <= v.len());
            (u64::from_be_bytes(read(v, pos + 8)?), 16)
        } else {
            (u64::from(n), 8)
        };
        require!((head..(2 << 40)).contains(&len));
        match &kind {
            b"jP  " => {
                require!(
                    pos == 0 && len == 12 && v.len() >= 12 && read::<4>(v, 8)? == [13, 10, 135, 10]
                );
                return crate::media::probe("jp2", v);
            }
            b"ftyp" => {
                require!(pos > 0 && len >= head + 8 && len <= 4096 && len.is_multiple_of(4));
                let Some(mut file) = crate::formats::probe("mp4", &v.suffix(pos)?)? else {
                    return Ok(None);
                };
                file.size += pos;
                return Ok(Some(file));
            }
            b"pnot" => {
                require!(len == 20);
                return crate::remain::probe("mdat", v);
            }
            b"moov" => {
                require!(len >= head + 8 && len <= 16 << 20);
                return crate::remain::probe("mdat", v);
            }
            b"mdat" => {
                require!(len > head);
                if v.len() - pos >= 16 {
                    require!(&read::<16>(v, pos)? != b"der.mdat\" anim=\"");
                }
                return crate::remain::probe("mdat", v);
            }
            b"wide" => require!(len == 8),
            b"cmov" | b"cmvd" | b"dcom" | b"frea" | b"free" | b"jp2h" | b"mdia" | b"meta"
            | b"PICT" | b"skip" | b"stbl" | b"thum" | b"trak" | b"uuid" => (),
            _ => return Ok(None),
        }
        pos += len;
    }
    Ok(None)
}

pub(super) fn mpeg(v: &View<'_>, kind: u8) -> Probe {
    require!(v.len() >= 12);
    let h = read::<8>(v, 4)?;
    if kind == 0xbb {
        // System header: six fixed octets followed by 3-byte stream bounds.
        let len = u16::from_be_bytes([h[0], h[1]]);
        require!(
            len >= 6
                && len.is_multiple_of(3)
                && h[2] & 128 != 0
                && h[4] & 1 != 0
                && h[6] & 32 != 0
                && h[7] & 127 == 127
        );
        return crate::media::probe("mpg", v);
    }
    // MPEG-4 Visual Object. Start codes in compressed video are byte aligned.
    require!(
        h[0] & 128 != 0
            && matches!((h[0] >> 3) & 15, 1 | 2)
            && h[0] & 7 != 0
            && (1..=14).contains(&(h[1] >> 4))
    );
    let mut layer = false;
    let mut picture = false;
    let mut pos = 6;
    let mut buf = [0; 16384];
    let end = v.len().min(512 << 20);
    while pos + 4 <= end {
        let n = (end - pos).min(buf.len() as u64) as usize;
        v.read_at(pos, &mut buf[..n])?;
        for i in memchr::memmem::find_iter(&buf[..n - 1], b"\0\0\x01") {
            match buf[i + 3] {
                0x20..=0x2f => layer = true,
                0xb6 if layer => picture = true,
                0xb1 if picture => return extent("mpg", pos + i as u64 + 4, Integrity::Structural),
                0xb0 | 0xb1 | 0xb9.. => return Ok(None),
                _ => (),
            }
        }
        pos += (n - 3) as u64;
        require!(layer || pos < 65536);
    }
    Ok(None)
}

pub(super) fn transport(v: &View<'_>, sig: &Signature) -> Probe {
    if sig.key == "m2ts" {
        return stream(v, if sig.offset == 215 { 4 } else { 0 });
    }
    // Both weak TS signatures can match at the same start. The scanner
    // coalesces same-key hits, so try each plausible packet alignment.
    for prefix in [0, 4] {
        if v.len() >= 5 * (188 + prefix)
            && read::<1>(v, prefix)? == [0x47]
            && let Some(file) = stream(v, prefix)?
        {
            return Ok(Some(file));
        }
    }
    Ok(None)
}

fn stream(v: &View<'_>, prefix: u64) -> Probe {
    let stride = 188 + prefix;
    let mut pos = 0;
    let mut payload = false;
    for _ in 0..16_000_000 {
        if v.len() - pos < stride {
            break;
        }
        let h = read::<5>(v, pos + prefix)?;
        let mode = (h[3] >> 4) & 3;
        if h[0] != 0x47 || mode == 0 || (mode == 2 && h[4] != 183) || (mode == 3 && h[4] > 182) {
            break;
        }
        payload |= mode & 1 != 0 && u16::from_be_bytes([h[1], h[2]]) & 0x1fff != 0x1fff;
        pos += stride;
    }
    require!(payload && pos >= 5 * stride && pos < 16_000_000 * stride);
    let ext = if prefix == 4 {
        let tag = read::<4>(v, 215)?;
        match &tag {
            b"HDMV" | b"HDPR" if read::<4>(v, 232)? == tag => "m2ts",
            b"SDVS" if read::<4>(v, 232)? == tag => "tod",
            _ => "ts",
        }
    } else if &read::<4>(v, 395)? == b"TSHV" {
        "m2t"
    } else {
        "ts"
    };
    extent(ext, pos, Integrity::Structural)
}
