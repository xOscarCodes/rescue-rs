use super::*;

pub(super) fn seven_zip(v: &View<'_>) -> Probe {
    let h = read::<32>(v, 0)?;
    require!(h[6] == 0 && crc32fast::hash(&h[12..]) == le32(&h[8..]));
    let off = u64::from_le_bytes(h[12..20].try_into().unwrap());
    let len = u64::from_le_bytes(h[20..28].try_into().unwrap());
    let Some(size) = off.checked_add(32).and_then(|n| n.checked_add(len)) else {
        return Ok(None);
    };
    let mut crc = crc32fast::Hasher::new();
    update_crc(v, size - len, len, &mut crc)?;
    require!(crc.finalize() == le32(&h[28..]));
    // Both headers checked, but packed files have not been decoded.
    complete(v, size, "7z", Integrity::Structural)
}

fn octal(bytes: &[u8]) -> Option<u64> {
    let digits = bytes.split(|&b| b == 0).next()?.trim_ascii();
    u64::from_str_radix(std::str::from_utf8(digits).ok()?, 8).ok()
}

pub(super) fn tar(v: &View<'_>) -> Probe {
    let mut pos = 0;
    for _ in 0..MAX_RECORDS {
        let h = read::<512>(v, pos)?;
        pos += 512;
        if h == [0; 512] {
            require!(pos > 512 && read::<512>(v, pos)? == [0; 512]);
            return complete(v, pos + 512, "tar", Integrity::Structural);
        }
        require!(h[0] != 0 && &h[257..262] == b"ustar");
        let sum = h[..148]
            .iter()
            .chain(&h[156..])
            .map(|&x| u64::from(x))
            .sum::<u64>()
            + 8 * 32;
        require!(octal(&h[148..156]) == Some(sum));
        let Some(size) = octal(&h[124..136]) else {
            return Ok(None);
        };
        pos += size.div_ceil(512) * 512;
    }
    Ok(None)
}

// Use the raw streaming API so malformed compressed data cannot be confused
// with a read error. Never allocate the claimed expanded size.
const MAX_EXPANDED: u64 = 512 << 20;
struct Stream {
    compressed: u64,
    expanded: u64,
    crc: u32,
}

fn inflate(v: &View<'_>, pos: u64, len: u64, limit: u64) -> io::Result<Option<Stream>> {
    let mut decoder = flate2::Decompress::new(false);
    let mut crc = crc32fast::Hasher::new();
    let mut input = [0; 16384];
    let mut output = [0; 16384];
    let mut buf = &input[..0];
    loop {
        let (before, produced) = (decoder.total_in(), decoder.total_out());
        if buf.is_empty() && before < len {
            let n = (len - before).min(input.len() as u64) as usize;
            v.read_at(pos + before, &mut input[..n])?;
            buf = &input[..n];
        }
        if v.cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        let Ok(status) = decoder.decompress(buf, &mut output, flate2::FlushDecompress::None) else {
            return Ok(None);
        };
        let (compressed, expanded) = (decoder.total_in(), decoder.total_out());
        require!(expanded <= limit);
        crc.update(&output[..(expanded - produced) as usize]);
        if status == flate2::Status::StreamEnd {
            return Ok(Some(Stream {
                compressed,
                expanded,
                crc: crc.finalize(),
            }));
        }
        if before == compressed && produced == expanded {
            if before == len {
                return truncated();
            }
            return Ok(None);
        }
        buf = &buf[(compressed - before) as usize..];
    }
}

pub(super) fn gzip(v: &View<'_>) -> Probe {
    let flags = read::<10>(v, 0)?[3];
    require!(flags & 0xe0 == 0);
    let mut pos = 10;
    if flags & 4 != 0 {
        pos += 2 + u64::from(le16(&read::<2>(v, pos)?));
    }
    if flags & 24 != 0 {
        let mut input = v.clone();
        input.seek(SeekFrom::Start(pos))?;
        let mut r = BufReader::new(input);
        for flag in [8, 16] {
            if flags & flag != 0 {
                let mut field = Read::by_ref(&mut r).take(65536);
                let n = field.skip_until(0)?;
                if n == 65536 {
                    return Ok(None);
                }
                if n == 0 || read::<1>(v, pos + n as u64 - 1)?[0] != 0 {
                    return truncated();
                }
                pos += n as u64;
            }
        }
    }
    if flags & 2 != 0 {
        let mut crc = crc32fast::Hasher::new();
        update_crc(v, 0, pos, &mut crc)?;
        require!(le16(&read::<2>(v, pos)?) == crc.finalize() as u16);
        pos += 2;
    }
    if pos >= v.len() {
        return truncated();
    }
    let Some(s) = inflate(v, pos, v.len() - pos, MAX_EXPANDED)? else {
        return Ok(None);
    };
    pos += s.compressed;
    let trailer = read::<8>(v, pos)?;
    require!(s.crc == le32(&trailer) && s.expanded == u64::from(le32(&trailer[4..])));
    complete(v, pos + 8, "gz", Integrity::Checksum)
}

mod zip;
pub(super) use zip::probe as zip;
