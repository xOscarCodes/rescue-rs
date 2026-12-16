use super::*;

fn xref(v: &View<'_>, eof: u64, previous: u64) -> io::Result<bool> {
    let mut before = [0; 128];
    let len = eof.min(128) as usize;
    let buf = &mut before[..len];
    v.read_at(eof - len as u64, buf)?;
    let Some(i) = memchr::memmem::rfind(buf, b"startxref") else {
        return Ok(false);
    };
    let value = buf[i + 9..].trim_ascii();
    let Some(offset) = std::str::from_utf8(value)
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
    else {
        return Ok(false);
    };
    let marker = eof - (len - i) as u64;
    if offset < previous.max(8) || offset >= marker {
        return Ok(false);
    }
    let mut dest = [0; 512];
    let data = &mut dest[..(marker - offset).min(512) as usize];
    v.read_at(offset, data)?;
    // PDF 1.5+ can point to a cross-reference stream object.
    Ok(data.starts_with(b"xref")
        || (data[0].is_ascii_digit()
            && memchr::memmem::find(data, b"obj").is_some()
            && memchr::memmem::find(data, b"/XRef").is_some()))
}

fn boundary(v: &View<'_>, pos: u64) -> io::Result<(u64, bool)> {
    let mut buf = [0; 256];
    let tail = &mut buf[..(v.len() - pos).min(256) as usize];
    v.read_at(pos, tail)?;
    let mut end = 0;
    while matches!(tail.get(end), Some(b' ' | b'\t')) {
        end += 1
    }
    if tail.get(end) == Some(&b'\r') {
        end += 1
    }
    if tail.get(end) == Some(&b'\n') {
        end += 1
    }
    let next = tail[end..].trim_ascii_start();
    let incremental = next.starts_with(b"xref")
        || (next.first().is_some_and(u8::is_ascii_digit)
            && memchr::memmem::find(next, b"obj").is_some_and(|i| i < 48));
    Ok((pos + end as u64, incremental))
}

pub(super) fn pdf(v: &View<'_>) -> Probe {
    let h = read::<4>(v, 5)?;
    require!(
        matches!(h[0], b'1' | b'2')
            && h[1] == b'.'
            && h[2].is_ascii_digit()
            && h[3].is_ascii_whitespace()
    );
    let mut pos = 9;
    let mut last = 0;
    let mut seen = false;
    let mut buf = [0; 16384];
    while v.len() - pos >= 5 {
        let block = &mut buf[..(v.len() - pos).min(16384) as usize];
        v.read_at(pos, block)?;
        for i in memchr::memmem::find_iter(block, b"%%EOF") {
            seen = true;
            let eof = pos + i as u64;
            if xref(v, eof, last)? {
                let (end, more) = boundary(v, eof + 5)?;
                last = end;
                if !more {
                    return complete(v, last, "pdf", Integrity::Structural);
                }
            }
        }
        pos += block.len() as u64 - 4;
    }
    if last > 0 {
        return complete(v, last, "pdf", Integrity::Structural);
    }
    if seen {
        return Ok(None);
    }
    truncated()
}
