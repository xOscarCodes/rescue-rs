use super::*;

/// These streams use contiguous records and have no central index.
/// Stop at the last complete record when the next type is unrecognized.
pub(super) fn records(v: &View<'_>, key: &str) -> Probe {
    let mut pos = 0;
    let mut header = 16;
    match key {
        "mlv" => {
            let h = read::<28>(v, 0)?;
            let n = le32(&h[4..]);
            require!(n >= 52);
            let part = le16(&h[24..]);
            let total = le16(&h[26..]);
            if total == 0 && part != 0 {
                return found(v, &format!("m{part:02}"), n);
            }
            require!(total == 0 || part < total);
            pos = n;
            header = 8;
        }
        "r3d" => {
            let h = read::<12>(v, 0)?;
            require!(h[10] == b'R' && h[11] == h[7]);
            if &h[4..8] == b"RED2" {
                return estimate(v, key, ESTIMATE);
            }
            require!(&h[4..8] == b"RED1" && be32(&h) >= 12);
            pos = be32(&h);
            header = 8;
        }
        _ => (),
    }
    for _ in 0..RECORDS {
        if pos + header > v.len() {
            return found(v, key, pos);
        }
        let mut h = [0u8; 16];
        v.read_at(pos, &mut h[..header as usize])?;
        let (length, last) = match key {
            "bvr" if &h[..4] == b"BLUE" => {
                let bytes = le32(&h[12..]);
                (bytes + 32, bytes == 0)
            }
            "dad" if &h[..4] == b"DHAV" && le32(&h[12..]) >= 16 => (le32(&h[12..]), false),
            "mlv"
                if h[..4].iter().all(u8::is_ascii_alphanumeric)
                    && &h[..4] != b"MLVI"
                    && le32(&h[4..]) >= 16 =>
            {
                (le32(&h[4..]), false)
            }
            "r3d" if h[4] == b'R' && !matches!(&h[4..8], b"RED1" | b"RED2") && be32(&h) >= 8 => {
                (be32(&h), &h[4..7] == b"REO")
            }
            _ => return found(v, key, pos),
        };
        if key == "mlv" && pos + length > v.len() {
            return found(v, key, pos);
        }
        pos += length;
        if last {
            return found(v, key, pos);
        }
    }
    Ok(None)
}

pub(super) fn idx(v: &View<'_>) -> Probe {
    require!(v.len() >= 48 && read::<4>(v, 24)? == *b"RT60");
    let mut pos = 0;
    let end = v.len().min(LIMIT) / 48 * 48;
    let mut data = vec![0; 48 * 1024];
    while pos < end {
        let n = (end - pos).min(data.len() as u64) as usize;
        v.read_at(pos, &mut data[..n])?;
        for r in data[..n].as_chunks::<48>().0 {
            if &r[..4] != b"RT60" {
                return found(v, "idx", pos);
            }
            pos += 48;
        }
    }
    found(v, "idx", pos)
}

pub(super) fn dv(v: &View<'_>) -> Probe {
    require!(v.len() >= 8);
    let mut size = 0;
    let mut pos = 0;
    for _ in 0..RECORDS {
        if pos + 8 > v.len() {
            break;
        }
        let h = read::<8>(v, pos)?;
        if h[..3] != [0x1f, 7, 0] || &h[5..8] != b"xxx" {
            break;
        }
        let frame = if h[3] & 128 == 0 { 120_000 } else { 144_000 };
        if size != 0 && size != frame {
            break;
        }
        size = frame;
        if pos + size > v.len() {
            break;
        }
        pos += size;
    }
    require!(pos != 0 && pos / size < RECORDS as u64);
    // Like PhotoRec, verify the DIF block IDs in the last two whole frames.
    let mut frame = vec![0; size as usize];
    for i in (pos / size).saturating_sub(2)..pos / size {
        v.read_at(i * size, &mut frame)?;
        if frame.as_chunks::<80>().0.iter().any(|b| b[1] & 15 != 7) {
            return found(v, "dv", i * size);
        }
    }
    found(v, "dv", pos)
}

pub(super) fn mdat(v: &View<'_>) -> Probe {
    if v.len() >= 16 && read::<16>(v, 0)? == *b"der.mdat\" anim=\"" {
        return Ok(None);
    }
    let mut pos = 0;
    for _ in 0..RECORDS {
        if pos + 8 > v.len() {
            return found(v, "mov", pos);
        }
        let h = read::<8>(v, pos)?;
        if !matches!(
            &h[4..],
            b"mdat"
                | b"cmov"
                | b"cmvd"
                | b"dcom"
                | b"frea"
                | b"free"
                | b"jp2h"
                | b"mdia"
                | b"meta"
                | b"moov"
                | b"PICT"
                | b"pnot"
                | b"skip"
                | b"stbl"
                | b"thum"
                | b"trak"
                | b"uuid"
                | b"wide"
                | b"moof"
                | b"mfra"
        ) {
            return found(v, "mov", pos);
        }
        let (size, min) = match be32(&h) {
            1 => (u64::from_be_bytes(read(v, pos + 8)?), 16),
            size => (size, 8),
        };
        if !(min..LIMIT - pos).contains(&size) {
            return found(v, "mov", pos);
        }
        pos += size;
    }
    Ok(None)
}

/// MXF KLV packets use BER lengths. Both the count and byte order matter,
/// including when the length isn't written in the common 0x83 form.
pub(super) fn mxf(v: &View<'_>) -> Probe {
    let mut pos = 0;
    let mut footer = None;
    for _ in 0..RECORDS {
        if v.len().saturating_sub(pos) < 17 || read::<4>(v, pos)? != [6, 14, 43, 52] {
            require!(footer.is_none());
            return found(v, "mxf", pos);
        }
        let h = read::<17>(v, pos)?;
        if pos == 0 {
            require!(h[13..15] == [2, 4]);
        } else if footer == Some(pos) {
            require!(h[13] == 4);
            footer = None;
        } else if h[4..11] == [2, 5, 1, 1, 13, 1, 2] && h[13] == 2 {
            return found(v, "mxf", pos);
        }
        let first = pos == 0;
        let mut payload = pos + 17;
        let length = if h[16] < 128 {
            u64::from(h[16])
        } else {
            let n = usize::from(h[16] & 127);
            require!((1..=8).contains(&n));
            let mut be = [0; 8];
            v.read_at(payload, &mut be[8 - n..])?;
            payload += n as u64;
            u64::from_be_bytes(be)
        };
        require!(length <= LIMIT && payload + length <= LIMIT);
        pos = payload + length;
        if first {
            require!(length >= 80);
            let p = u64::from_be_bytes(read(v, payload + 24)?);
            if p != 0 {
                require!(p >= pos && p < LIMIT);
                if p >= v.len() {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                pos = p;
                footer = Some(p);
            }
        }
    }
    Ok(None)
}
