use super::*;
use std::io::{BufReader, Read};

/// JNG uses IEND, MNG can contain multiple IENDs before MEND.
/// Validate every chunk's CRC, including unknown ancillary chunks.
pub(super) fn network_graphics(v: &View<'_>, multiple: bool) -> Probe {
    let mut pos = 8;
    let mut data = false;
    let mut buf = [0; 16384];
    for _ in 0..1_000_000 {
        let len = u64::from(u32::from_be_bytes(read(v, pos)?));
        let kind = read::<4>(v, pos + 4)?;
        require!(len <= i32::MAX as u64 && kind.iter().all(u8::is_ascii_alphabetic));
        if pos == 8 {
            require!(if multiple {
                kind == *b"MHDR" && len == 28
            } else {
                kind == *b"JHDR" && len == 16
            });
            require!(
                u32::from_be_bytes(read(v, pos + 8)?) > 0
                    && u32::from_be_bytes(read(v, pos + 12)?) > 0
            );
        } else {
            require!(&kind != b"MHDR" && (multiple || &kind != b"JHDR"));
        }
        if pos + 12 + len > v.len() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let mut crc = crc32fast::Hasher::new();
        crc.update(&kind);
        pos += 8;
        let end = pos + len;
        while pos < end {
            let n = (end - pos).min(buf.len() as u64) as usize;
            v.read_at(pos, &mut buf[..n])?;
            crc.update(&buf[..n]);
            pos += n as u64;
        }
        require!(crc.finalize() == u32::from_be_bytes(read(v, pos)?));
        pos += 4;
        data |= &kind == b"JDAT" && len > 0;
        if multiple && &kind == b"MEND" {
            require!(len == 0);
            return extent("mng", pos, Integrity::Checksum);
        }
        if !multiple && &kind == b"IEND" {
            require!(data && len == 0);
            return extent("jng", pos, Integrity::Checksum);
        }
    }
    Ok(None)
}

/// Parse plain Netpbm without retaining any pixel data. P1 permits adjacent
/// bits. P2/P3 samples are decimal numbers separated by whitespace.
pub(super) fn netpbm(v: &View<'_>, kind: u8) -> Probe {
    let (ext, channels) = match kind {
        b'1' => ("pbm", 1),
        b'2' => ("pgm", 1),
        _ => ("ppm", 3),
    };
    let headers = if kind == b'1' { 2 } else { 3 };
    let mut fields = [0u64, 0, 1];
    let mut count = 0;
    let mut remaining = 0;
    let mut number = None;
    let mut comment = false;
    let mut pos = 2;
    const LIMIT: u64 = 256 << 20;
    let bytes = BufReader::new(v.suffix(2)?).take(LIMIT).bytes();
    for byte in bytes {
        pos += 1;
        let b = byte?;
        if comment {
            comment = !matches!(b, b'\r' | b'\n');
            continue;
        }
        if b.is_ascii_digit() {
            let digit = u64::from(b - b'0');
            if count == headers && kind == b'1' {
                require!(remaining > 0 && digit <= 1);
                remaining -= 1;
                if remaining == 0 {
                    // As with P2/P3, include the terminating separator.
                    number = Some(digit);
                } else {
                    continue;
                }
            } else {
                let value = number.unwrap_or(0) * 10 + digit;
                require!(value <= 1_000_000);
                number = Some(value);
            }
            if pos != v.len() {
                continue;
            }
        } else {
            require!(b.is_ascii_whitespace() || b == b'#');
            comment = b == b'#';
        }
        let Some(value) = number.take() else { continue };
        if count < headers {
            require!(value > 0);
            fields[count] = value;
            count += 1;
            if count == headers {
                require!(fields[2] <= 65535);
                remaining = fields[0] * fields[1] * channels;
                require!(remaining <= LIMIT);
            }
            continue;
        }
        require!(value <= fields[2]);
        if kind != b'1' {
            remaining -= 1;
        }
        if remaining == 0 {
            if b == b'\r' && pos < v.len() && read::<1>(v, pos)?[0] == b'\n' {
                pos += 1;
            }
            return extent(ext, pos, Integrity::Structural);
        }
    }
    Ok(None)
}

/// Single-byte trigger. Validate all header fields before any possible EOF
/// salvage. The original RLE parser handles additional versions identically.
pub(super) fn pcx(v: &View<'_>) -> Probe {
    require!(v.len() >= 128);
    let h = read::<128>(v, 0)?;
    require!(
        matches!(h[1], 0 | 2..=5)
            && h[2] <= 1
            && matches!(h[3], 1 | 2 | 4 | 8 | 24)
            && h[64] == 0
            && (1..=4).contains(&h[65])
            && h[74..76] == [0; 2]
            && h[126..128] == [0; 2]
    );
    if h[2] == 1 {
        return crate::media::probe("pcx", v);
    }
    let le = |at: usize| u64::from(u16::from_le_bytes([h[at], h[at + 1]]));
    require!(le(8) >= le(4) && le(10) >= le(6));
    let width = le(8) - le(4) + 1;
    let height = le(10) - le(6) + 1;
    let stride = le(66);
    require!(stride.is_multiple_of(2) && stride >= (width * u64::from(h[3])).div_ceil(8));
    let mut size = 128 + stride * height * u64::from(h[65]);
    require!(size <= 1 << 30);
    if h[65] == 1 && h[3] == 8 && size < v.len() && read::<1>(v, size)?[0] == 12 {
        size += 769;
    }
    if size > v.len() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    extent("pcx", size, Integrity::Structural)
}
