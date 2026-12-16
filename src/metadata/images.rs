use super::*;

pub(super) fn png(v: &View<'_>, out: &mut Metadata) -> io::Result<()> {
    let mut p = 8;
    let mut extra = 65536;
    for _ in 0..4096 {
        if v.len() - p < 12 {
            break;
        }
        let mut h = [0; 8];
        v.read_at(p, &mut h)?;
        let n = u32::from_be_bytes(h[..4].try_into().unwrap()) as u64;
        let key = &h[4..];
        if p == 8 && (key != b"IHDR" || n != 13) || n + 12 > v.len() - p || key == b"IEND" {
            break;
        }
        if ((key == b"tIME" && n == 7) || (key == b"tEXt" && n <= 4096)) && n + 4 <= extra {
            extra -= n + 4;
            let chunk = bytes(v, p + 8, n as usize + 4)?;
            let (data, crc) = chunk.split_at(n as usize);
            let mut hash = crc32fast::Hasher::new();
            hash.update(key);
            hash.update(data);
            if hash.finalize().to_be_bytes() == crc {
                if let [a, b, m, d, h, min, s] = *data
                    && key == b"tIME"
                {
                    if let Some(t) = Time::new(
                        [
                            u16::from_be_bytes([a, b]).into(),
                            m.into(),
                            d.into(),
                            h.into(),
                            min.into(),
                            s.into(),
                        ],
                        Some(0),
                    ) {
                        out.time("PNG tIME", t);
                    }
                } else if let Some(title) = data.strip_prefix(b"Title\0") {
                    let name: String = title.iter().copied().map(char::from).collect();
                    out.name("PNG tEXt Title", &name);
                }
            }
        }
        p += n + 12;
    }
    Ok(())
}

pub(super) fn photo(mut b: &[u8], out: &mut Metadata) -> Option<()> {
    let standalone = !b.starts_with(b"\xff\xd8");
    if let Some(mut jpeg) = b.strip_prefix(b"\xff\xd8") {
        loop {
            jpeg = jpeg.strip_prefix(b"\xff")?;
            while jpeg.first() == Some(&255) {
                jpeg = &jpeg[1..];
            }
            let (&marker, rest) = jpeg.split_first()?;
            if matches!(marker, 0xda | 0xd9) {
                return None;
            }
            let length = u16::from_be_bytes(rest.get(..2)?.try_into().ok()?) as usize;
            let payload = rest.get(2..length)?;
            if marker == 0xe1
                && let Some(exif) = payload.strip_prefix(b"Exif\0\0")
            {
                b = exif;
                break;
            }
            jpeg = &rest[length..];
        }
    }
    let little = match b.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        b"IIRO" | b"IIU\0" | b"II\xbc\x01" if standalone => true,
        _ => return None,
    };
    // Each table is bounded by its APP1 payload or the TIFF prefix. Only
    // follow the Exif pointer once, never thumbnail or maker-note chains.
    let word = |raw: &[u8]| -> u16 {
        let a = [raw[0], raw[1]];
        if little {
            u16::from_le_bytes(a)
        } else {
            u16::from_be_bytes(a)
        }
    };
    let long = |raw: &[u8]| -> usize {
        let a = [raw[0], raw[1], raw[2], raw[3]];
        (if little {
            u32::from_le_bytes(a)
        } else {
            u32::from_be_bytes(a)
        }) as usize
    };
    let directory = |at: usize| -> Option<&[u8]> {
        if at < 8 {
            return None;
        }
        let raw = b.get(at..)?;
        let n = word(raw.get(..2)?) as usize;
        raw.get(2..2 + 12 * n)
    };
    let entry = |dir: &'_ [u8], tag: u16| -> Option<[u8; 12]> {
        dir.as_chunks::<12>()
            .0
            .iter()
            .copied()
            .find(|e| word(e) == tag)
    };
    let ascii = |dir: &[u8], tag: u16| -> Option<&[u8]> {
        let e = entry(dir, tag)?;
        let n = long(&e[4..]);
        if word(&e[2..]) != 2 || !(5..=4096).contains(&n) {
            return None;
        }
        b.get(long(&e[8..])..)?.get(..n)?.strip_suffix(b"\0")
    };
    let root = directory(long(b.get(4..8)?))?;
    if let Some(name) = ascii(root, 0x10e)
        && let Ok(title) = std::str::from_utf8(name)
    {
        out.name("TIFF ImageDescription", title);
    }
    let exif = entry(root, 0x8769)
        .filter(|e| word(&e[2..]) == 4 && long(&e[4..]) == 1)
        .and_then(|e| directory(long(&e[8..])))
        .unwrap_or_default();
    for (tag, tz, label) in [
        (0x9003, 0x9011, "Exif DateTimeOriginal"),
        (0x9004, 0x9012, "Exif DateTimeDigitized"),
        (0x132, 0x9010, "TIFF DateTime"),
    ] {
        let Some(raw) = ascii(exif, tag).or_else(|| ascii(root, tag)) else {
            continue;
        };
        if raw.len() != 19 || [raw[4], raw[7], raw[10], raw[13], raw[16]] != *b":: ::" {
            continue;
        }
        let digits: Vec<_> = raw.iter().copied().filter(u8::is_ascii_digit).collect();
        let offset = ascii(exif, tz).or_else(|| ascii(root, tz)).and_then(zone);
        if let Some(t) = Time::digits(&digits, offset) {
            out.time(label, t);
            break;
        }
    }
    Some(())
}
