use super::*;
use memchr::memmem;

fn ws(b: &[u8]) -> &[u8] {
    b.trim_ascii_start()
}

fn number(b: &[u8]) -> Option<(&[u8], &[u8])> {
    let n = b.iter().position(|c| !c.is_ascii_digit())?;
    (n != 0 && n <= 10 && b[n].is_ascii_whitespace()).then(|| (&b[..n], ws(&b[n..])))
}

// Restrict extraction to a flat, uncompressed Info dictionary identified
// by a traditional trailer. A /Title in bookmark content is not a title.
pub(super) fn info(b: &[u8], out: &mut Metadata) -> Option<()> {
    let tail = ws(&b[memmem::rfind(b, b"trailer")? + 7..]).strip_prefix(b"<<")?;
    let tail = &tail[..memmem::find(tail, b">>")?];
    if memmem::find(tail, b"/Encrypt").is_some() {
        return None;
    }
    let reference = &tail[memmem::find(tail, b"/Info")? + 5..];
    if !reference.first()?.is_ascii_whitespace() {
        return None;
    }
    let (id, rest) = number(ws(reference))?;
    let (generation, rest) = number(rest)?;
    rest.strip_prefix(b"R")?;
    let mut needle = id.to_vec();
    needle.push(b' ');
    needle.extend_from_slice(generation);
    needle.extend_from_slice(b" obj");
    let p = memmem::rfind(b, &needle)?;
    if p != 0 && !b[p - 1].is_ascii_whitespace() {
        return None;
    }
    let obj = ws(&b[p + needle.len()..]).strip_prefix(b"<<")?;
    let mut fields = ws(&obj[..obj.len().min(16384)]);
    let (mut title, mut created, mut modified) = (None, None, None);
    loop {
        if let Some(end) = fields.strip_prefix(b">>") {
            ws(end).strip_prefix(b"endobj")?;
            break;
        }
        let key = fields.strip_prefix(b"/")?;
        let n = key
            .iter()
            .position(|c| c.is_ascii_whitespace() || b"(<[/".contains(c))?;
        fields = ws(&key[n..]);
        if let Some(name) = fields.strip_prefix(b"/") {
            // For example /Trapped /False.
            fields = ws(&name[name
                .iter()
                .position(|c| c.is_ascii_whitespace() || b"/>".contains(c))?..]);
            continue;
        }
        let (data, rest) = string(fields)?;
        fields = ws(rest);
        match &key[..n] {
            b"Title" => title = decode(&data),
            b"CreationDate" => created = date(&data),
            b"ModDate" => modified = date(&data),
            _ => (),
        }
    }
    if let Some(s) = title {
        out.name("PDF Info Title", &s);
    }
    if let Some(t) = modified {
        out.time("PDF Info ModDate", t);
    } else if let Some(t) = created {
        out.time("PDF Info CreationDate", t);
    }
    Some(())
}

fn string(b: &[u8]) -> Option<(Vec<u8>, &[u8])> {
    let mut bytes = Vec::new();
    if let Some(hex) = b.strip_prefix(b"<") {
        let end = hex.iter().position(|&c| c == b'>')?;
        let mut high = None;
        for &byte in &hex[..end] {
            if byte.is_ascii_whitespace() {
                continue;
            }
            let digit = char::from(byte).to_digit(16)? as u8;
            if let Some(h) = high.take() {
                bytes.push(h | digit);
            } else {
                high = Some(digit << 4);
            }
        }
        bytes.extend(high);
        return Some((bytes, &hex[end + 1..]));
    }
    let mut raw = b.strip_prefix(b"(")?;
    let mut depth = 0;
    loop {
        let (&c, rest) = raw.split_first()?;
        raw = rest;
        match c {
            b')' if depth == 0 => return Some((bytes, raw)),
            b')' => {
                depth -= 1;
                bytes.push(c);
            }
            b'(' => {
                depth += 1;
                bytes.push(c);
            }
            b'\\' => {
                let (&esc, rest) = raw.split_first()?;
                raw = rest;
                match esc {
                    b'\n' => (),
                    b'\r' => raw = raw.strip_prefix(b"\n").unwrap_or(raw),
                    b'n' | b'r' | b't' | b'b' | b'f' => bytes.push(b' '),
                    b'0'..=b'7' => {
                        let mut code = esc - b'0';
                        for _ in 0..2 {
                            let Some((&digit @ b'0'..=b'7', tail)) = raw.split_first() else {
                                break;
                            };
                            code = (code << 3) | (digit - b'0');
                            raw = tail;
                        }
                        bytes.push(code);
                    }
                    _ => bytes.push(esc),
                }
            }
            _ => bytes.push(c),
        }
    }
}

fn decode(b: &[u8]) -> Option<String> {
    if let Some(utf16) = b.strip_prefix(b"\xfe\xff") {
        let (units, end) = utf16.as_chunks::<2>();
        if !end.is_empty() {
            return None;
        }
        return String::from_utf16(
            &units
                .iter()
                .copied()
                .map(u16::from_be_bytes)
                .collect::<Vec<_>>(),
        )
        .ok();
    }
    Some(std::str::from_utf8(b).ok()?.to_string())
}

fn date(b: &[u8]) -> Option<Time> {
    let s = b.strip_prefix(b"D:")?;
    let offset = match s.get(14..)? {
        [] => None,
        b"Z" => Some(0),
        [sign, a, b, b'\'', c, d] | [sign, a, b, b'\'', c, d, b'\''] => {
            Some(zone(&[*sign, *a, *b, b':', *c, *d])?)
        }
        _ => return None,
    };
    Time::digits(&s[..14], offset)
}
