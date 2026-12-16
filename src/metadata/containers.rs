use super::*;

fn word(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn long(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

pub(super) fn riff(v: &View<'_>, h: &[u8], out: &mut Metadata) -> io::Result<()> {
    let end = 8 + u64::from(long(h, 4));
    if end > v.len() || !matches!(&h[8..], b"WAVE" | b"AVI " | b"WEBP") {
        return Ok(());
    }
    let mut p = 12;
    let mut remaining = 65536;
    for _ in 0..4096 {
        if p + 8 > end {
            break;
        }
        let mut chunk = [0; 8];
        v.read_at(p, &mut chunk)?;
        let n = u64::from(long(&chunk, 4));
        p += 8;
        if n > end - p {
            break;
        }
        if &chunk[..4] == b"LIST" && n >= 4 && n <= remaining {
            remaining -= n;
            let list = bytes(v, p, n as usize)?;
            if let Some(mut items) = list.strip_prefix(b"INFO") {
                while items.len() >= 8 {
                    let len = long(items, 4) as usize;
                    let Some(data) = items[8..].get(..len) else {
                        break;
                    };
                    let text = data.strip_suffix(b"\0").unwrap_or(data);
                    if &items[..4] == b"INAM"
                        && let Ok(title) = std::str::from_utf8(text)
                    {
                        out.name("RIFF INFO INAM", title);
                    }
                    if &items[..4] == b"ICRD"
                        && text.len() == 19
                        && [text[4], text[7], text[10], text[13], text[16]] == *b"-- ::"
                    {
                        let digits: Vec<_> =
                            text.iter().copied().filter(u8::is_ascii_digit).collect();
                        if let Some(t) = Time::digits(&digits, None) {
                            out.time("RIFF INFO ICRD", t);
                        }
                    }
                    let Some(rest) = items.get(8 + len + (len % 2)..) else {
                        break;
                    };
                    items = rest;
                }
            }
        }
        p += n + (n % 2);
    }
    Ok(())
}

pub(super) fn zip(v: &View<'_>, out: &mut Metadata) -> io::Result<()> {
    let n = v.len().min(65535 + 22);
    let end = bytes(v, v.len() - n, n as usize)?;
    let Some(pos) = end.windows(22).rposition(|e| e.starts_with(b"PK\x05\x06")) else {
        return Ok(());
    };
    let e = &end[pos..];
    let entries = word(e, 10);
    let len = long(e, 12) as u64;
    let off = long(e, 16) as u64;
    if long(e, 4) == 0
        && entries == word(e, 8)
        && (1..=8192).contains(&entries)
        && 22 + word(e, 20) as usize == e.len()
        && len <= 1 << 20
        && off + len == v.len() - e.len() as u64
        && let Some(found) = central(&bytes(v, off, len as usize)?, entries, off)
    {
        *out = found;
    }
    Ok(())
}

fn central(mut b: &[u8], count: u16, central_start: u64) -> Option<Metadata> {
    let mut latest_dos = None;
    let mut latest_utc = None;
    let mut all_utc = true;
    let mut out = Metadata::default();
    for index in 0..count {
        let h = b.get(..46)?;
        if !h.starts_with(b"PK\x01\x02")
            || word(h, 34) != 0
            || u64::from(long(h, 42)) + 30 > central_start
        {
            return None;
        }
        let name_end = 46 + word(h, 28) as usize;
        let extra_end = name_end + word(h, 30) as usize;
        let name = b.get(46..name_end)?;
        let extra = b.get(name_end..extra_end)?;
        b = b.get(extra_end + word(h, 32) as usize..)?;
        if index == 0
            && let Ok(name) = std::str::from_utf8(name)
            && let Some(first) = name.split(['/', '\\']).next()
        {
            let stem = first.rsplit_once('.').map_or(first, |x| x.0);
            if !matches!(
                stem,
                "[Content_Types]" | "mimetype" | "META-INF" | "__MACOSX"
            ) {
                out.name("ZIP first entry", stem);
            }
        }
        if name.ends_with(b"/") {
            continue;
        }
        if let Some(stamp) = extended_timestamp(extra) {
            latest_utc = latest_utc.max(Some(stamp));
        } else {
            all_utc = false;
        }
        let (d, t) = (word(h, 14) as i32, word(h, 12) as i32);
        if (d, t) != (33, 0) {
            let time = [
                (d >> 9) + 1980,
                (d >> 5) & 15,
                d & 31,
                t >> 11,
                (t >> 5) & 63,
                (t & 31) * 2,
            ];
            if Time::new(time, None).is_some() {
                latest_dos = latest_dos.max(Some(time));
            }
        }
    }
    if !b.is_empty() {
        return None;
    }
    if let Some(s) = latest_utc.filter(|_| all_utc) {
        out.time("ZIP latest extended mtime", Time::from_unix(s));
    } else if let Some(t) = latest_dos {
        out.time("ZIP latest DOS mtime", Time(t, None));
    }
    Some(out)
}

fn extended_timestamp(mut extra: &[u8]) -> Option<u32> {
    while extra.len() >= 4 {
        let data = extra[4..].get(..word(extra, 2) as usize)?;
        if word(extra, 0) == 0x5455 && data.len() >= 5 && data[0] & 1 != 0 {
            // Extended timestamps are signed 32-bit Unix seconds.
            let t = long(data, 1);
            return (t <= i32::MAX as u32).then_some(t);
        }
        extra = &extra[4 + data.len()..];
    }
    None
}

pub(super) fn gzip(b: &[u8], out: &mut Metadata) -> Option<()> {
    let flags = *b.get(3)?;
    if flags & 0xe0 != 0 {
        return None;
    }
    let mut rest = b.get(10..)?;
    if flags & 4 != 0 {
        let n = word(rest.get(..2)?, 0) as usize;
        rest = rest.get(2 + n..)?;
    }
    let mut filename = None;
    for bit in [8, 16] {
        if flags & bit != 0 {
            let n = rest.iter().position(|&c| c == 0)?;
            if bit == 8 {
                filename = Some(
                    rest[..n]
                        .iter()
                        .copied()
                        .map(char::from)
                        .collect::<String>(),
                );
            }
            rest = &rest[n + 1..];
        }
    }
    if flags & 2 != 0 {
        let expected = word(rest.get(..2)?, 0);
        if crc32fast::hash(&b[..b.len() - rest.len()]) as u16 != expected {
            return None;
        }
    }
    if let Some(name) = filename {
        out.name("gzip FNAME", &name);
    }
    let seconds = long(b, 4);
    if seconds != 0 {
        out.time("gzip MTIME", Time::from_unix(seconds));
    }
    Some(())
}
