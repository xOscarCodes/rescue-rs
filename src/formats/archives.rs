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

// Locate EOCD by requiring a directory ending at this exact relative
// offset. This handles members with data descriptors and embedded ZIPs.
pub(super) fn zip(v: &View<'_>) -> Probe {
    // WinZip's optional single-volume spanning marker precedes the
    // first local header. Keep it in the recovered file.
    let prefix = if read::<4>(v, 0)? == *b"PK00" { 4 } else { 0 };
    let local = read::<30>(v, prefix)?;
    require!(&local[..4] == b"PK\x03\x04");
    require!(le16(&local[26..]) > 0 && le16(&local[4..]) <= 100);
    let first = u64::from(le32(&local[18..]));
    require!(first < u64::from(u32::MAX));
    let mut pos =
        prefix + 30 + u64::from(le16(&local[26..])) + u64::from(le16(&local[28..])) + first;
    // Seek over declared payloads. Only switch to a byte search for the
    // directory or when a data descriptor leaves the length unknown.
    if le16(&local[6..]) & 8 == 0 {
        for _ in 1..u16::MAX {
            if read::<4>(v, pos)? != *b"PK\x03\x04" {
                break;
            }
            let entry = read::<30>(v, pos)?;
            if le16(&entry[6..]) & 8 != 0 {
                break;
            }
            pos += 30
                + u64::from(le16(&entry[26..]))
                + u64::from(le16(&entry[28..]))
                + u64::from(le32(&entry[18..]));
        }
    }
    let mut buf = [0; 16384];
    let mut seen = false;
    while pos < v.len() && v.len() - pos >= 4 {
        let chunk = &mut buf[..(v.len() - pos).min(16384) as usize];
        v.read_at(pos, chunk)?;
        for i in memchr::memmem::find_iter(chunk, b"PK\x05\x06") {
            seen = true;
            let eocd = pos + i as u64;
            let end = read::<22>(v, eocd)?;
            let count = le16(&end[10..]);
            let stored = u64::from(le32(&end[16..]));
            let len = u64::from(le32(&end[12..]));
            // Some producers count PK00 in offsets, others prepend it.
            // Require one consistent origin across the whole directory.
            let origin = if stored + len == eocd { 0 } else { prefix };
            let start = stored + origin;
            // A local header inside another ZIP sees that ZIP's directory
            // farther back than its own candidate start. Stop there.
            if start + len > eocd
                && len >= 46
                && len <= eocd
                && read::<4>(v, eocd - len)? == *b"PK\x01\x02"
            {
                return Ok(None);
            }
            if start + len != eocd || start < 30 || len < 46 {
                continue;
            }
            require!(end[4..8] == [0; 4] && count > 0 && count == le16(&end[8..]));
            let Some(ext) = directory(v, start, eocd, count, prefix, origin)? else {
                return Ok(None);
            };
            return complete(
                v,
                eocd + 22 + u64::from(le16(&end[20..])),
                ext,
                Integrity::Structural,
            );
        }
        pos += chunk.len() as u64 - 3;
    }
    if seen {
        return Ok(None);
    }
    truncated()
}

// Validate classic single-volume ZIPs. Names are only compared, never used
// as filesystem paths. Unencrypted STORE/DEFLATE entries also get CRC checks.
fn directory(
    v: &View<'_>,
    start: u64,
    end: u64,
    count: u16,
    prefix: u64,
    origin: u64,
) -> io::Result<Option<&'static str>> {
    let mut pos = start;
    let mut types = false;
    let mut ext = "zip";
    let mut remaining = MAX_EXPANDED;
    let mut first = false;
    // The central directory may list members out of order. There is at
    // most one interval per record, bounded by the classic ZIP u16 count.
    let mut ranges = std::collections::BTreeMap::new();
    for _ in 0..count {
        require!(pos + 46 <= end);
        let h = read::<46>(v, pos)?;
        require!(&h[..4] == b"PK\x01\x02" && le16(&h[34..]) == 0);
        let flags = le16(&h[8..]);
        let method = le16(&h[10..]);
        let crc = le32(&h[16..]);
        let compressed = u64::from(le32(&h[20..]));
        let expanded = u64::from(le32(&h[24..]));
        let n = usize::from(le16(&h[28..]));
        let off = origin + u64::from(le32(&h[42..]));
        require!(off >= prefix);
        first |= off == prefix;
        let next = pos + 46 + n as u64 + u64::from(le16(&h[30..])) + u64::from(le16(&h[32..]));
        require!(next <= end && n > 0 && off + 30 <= start);
        let local = read::<30>(v, off)?;
        require!(
            &local[..4] == b"PK\x03\x04" && local[6..10] == h[8..12] && local[26..28] == h[28..30]
        );
        let data = off + 30 + n as u64 + u64::from(le16(&local[28..]));
        let stop = data + compressed;
        require!(stop <= start);
        let mut name = vec![0; n];
        let mut original = vec![0; n];
        v.read_at(pos + 46, &mut name)?;
        v.read_at(off + 30, &mut original)?;
        require!(name == original);
        match name.as_slice() {
            b"[Content_Types].xml" => types = true,
            b"word/document.xml" => ext = "docx",
            b"xl/workbook.xml" => ext = "xlsx",
            b"ppt/presentation.xml" => ext = "pptx",
            _ => {}
        }
        let mut local_end = stop;
        if flags & 8 == 0 {
            require!(local[14..26] == h[16..28]);
        } else {
            require!(stop + 12 <= start);
            let descriptor = read::<12>(v, stop)?;
            local_end += 12;
            if descriptor != h[16..28] {
                local_end += 4;
                require!(
                    &descriptor[..4] == b"PK\x07\x08"
                        && stop + 16 <= start
                        && read::<12>(v, stop + 4)? == h[16..28]
                );
            }
        }
        // Existing ranges are disjoint. Of the ranges starting before
        // local_end, the last one also has the greatest end offset.
        if let Some((_, &previous_end)) = ranges.range(..local_end).next_back() {
            require!(previous_end <= off);
        }
        ranges.insert(off, local_end);
        if flags & 1 == 0 {
            match method {
                0 => {
                    require!(compressed == expanded);
                    let mut sum = crc32fast::Hasher::new();
                    update_crc(v, data, compressed, &mut sum)?;
                    require!(sum.finalize() == crc);
                }
                8 if expanded <= remaining => {
                    let stream = match inflate(v, data, compressed, expanded) {
                        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
                        other => other?,
                    };
                    let Some(stream) = stream else {
                        return Ok(None);
                    };
                    require!(
                        stream.compressed == compressed
                            && stream.expanded == expanded
                            && stream.crc == crc
                    );
                    remaining -= expanded;
                }
                _ => {}
            }
        }
        pos = next;
    }
    require!(first && pos == end);
    Ok(Some(if types { ext } else { "zip" }))
}
