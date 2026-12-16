use super::*;
use flate2::{Decompress, FlushDecompress, Status};
use quick_xml::{Reader, events::Event};

// Check a complete zlib member including its trailer. Retain only the
// requested prefix, charging all output to the shared expansion budget.
fn zlib(
    v: &View<'_>,
    start: u64,
    size: u64,
    keep: usize,
    budget: &mut u64,
) -> io::Result<Option<(Vec<u8>, u64)>> {
    require!(start <= v.len() && size <= v.len() - start);
    let mut decoder = Decompress::new(true);
    let mut input = [0; 16384];
    let mut output = [0; 16384];
    let mut bytes = &input[..0];
    let mut prefix = Vec::new();
    loop {
        let from = decoder.total_in();
        let before = decoder.total_out();
        if bytes.is_empty() && from < size {
            let n = (size - from).min(input.len() as u64) as usize;
            v.read_at(start + from, &mut input[..n])?;
            bytes = &input[..n];
        }
        if v.cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        let Ok(status) = decoder.decompress(bytes, &mut output, FlushDecompress::None) else {
            return Ok(None);
        };
        let used = decoder.total_in() - from;
        let n = decoder.total_out() - before;
        require!(n <= *budget);
        *budget -= n;
        prefix.extend(&output[..(n as usize).min(keep - prefix.len())]);
        if status == Status::StreamEnd {
            require!(decoder.total_in() == size);
            return Ok(Some((prefix, decoder.total_out())));
        }
        require!(used != 0 || n != 0);
        bytes = &bytes[used as usize..];
    }
}

// MATLAB Level 5 files have a stream of top-level matrices. Compressed
// records, unlike ordinary elements, are not padded to an eight-byte boundary.
pub(super) fn mat(v: &View<'_>) -> Probe {
    let h = read::<128>(v, 0)?;
    require!(&h[..7] == b"MATLAB ");
    let word = match &h[124..] {
        b"\0\x01IM" => le32,
        b"\x01\0MI" => be32,
        _ => return Ok(None),
    };
    let mut pos = 128;
    let mut budget = 128 << 20;
    for _ in 0..65536 {
        if v.len() - pos < 8 {
            return Ok((pos > 128).then_some(pos));
        }
        let tag = read::<8>(v, pos)?;
        let ty = word(&tag);
        let len = word(&tag[4..]);
        if !matches!(ty, 14 | 15) {
            return Ok((pos > 128).then_some(pos));
        }
        require!(len > 0 && len <= v.len() - pos - 8);
        let (head, size) = if ty == 15 {
            require!(len <= 128 << 20);
            let Some(result) = zlib(v, pos + 8, len, 32, &mut budget)? else {
                return Ok(None);
            };
            result
        } else {
            require!(len >= 24);
            (read::<32>(v, pos)?.to_vec(), len + 8)
        };
        require!(
            size >= 48
                && size.is_multiple_of(8)
                && word(&head) == 14
                && word(&head[4..]) == size - 8
        );
        // Array flags and dimension vector, before the variable name.
        require!(
            word(&head[8..]) == 6
                && word(&head[12..]) == 8
                && (1..=17).contains(&(word(&head[16..]) & 255))
        );
        let dimensions = word(&head[28..]);
        require!(
            word(&head[24..]) == 5
                && dimensions >= 8
                && dimensions.is_multiple_of(4)
                && 40 + dimensions <= size
        );
        pos += 8 + len;
    }
    Ok(None)
}

pub(super) fn xar(v: &View<'_>) -> Probe {
    let h = read::<28>(v, 0)?;
    let header = be16(&h[4..]);
    let packed = be64(&h[8..]);
    let plain = be64(&h[16..]);
    let algorithm = be32(&h[24..]);
    require!(&h[..4] == b"xar!" && header >= 28 && be16(&h[6..]) == 1 && algorithm <= 4);
    require!((1..=16 << 20).contains(&plain) && (1..=16 << 20).contains(&packed));
    let mut budget = plain;
    let Some((toc, len)) = zlib(v, header, packed, plain as usize, &mut budget)? else {
        return Ok(None);
    };
    require!(len == plain);
    let Ok(text) = std::str::from_utf8(&toc) else {
        return Ok(None);
    };
    let Some(heap) = heap_size(text, algorithm) else {
        return Ok(None);
    };
    Ok((header + packed).checked_add(heap))
}

#[derive(Default)]
struct Region {
    offset: Option<u64>,
    length: Option<u64>,
    size: Option<u64>,
}

// Data and extended attributes use their stored length. The TOC digest
// and signatures have a size instead. Ignore path names and never expand
// a DTD or resolve external data.
fn heap_size(text: &str, algorithm: u64) -> Option<u64> {
    let mut xml = Reader::from_str(text);
    xml.config_mut().expand_empty_elements = true;
    xml.config_mut().trim_text(true);
    let mut stack = Vec::<(String, Region)>::new();
    let mut root = false;
    let mut toc = false;
    let mut checksum = false;
    let mut end = 0;
    for _ in 0..1_000_000 {
        let item = xml.read_event().ok()?;
        // A number must be one plain text value. Ignoring an entity
        // between its digits would silently shorten an extent.
        if stack
            .last()
            .is_some_and(|(tag, _)| matches!(tag.as_str(), "offset" | "length" | "size"))
            && !matches!(&item, Event::Text(_) | Event::End(_))
        {
            return None;
        }
        match item {
            Event::Start(tag) => {
                let name = tag.name().0;
                if stack.len() >= 128 || name.len() > 256 {
                    return None;
                }
                if stack.is_empty() {
                    if root || name != "xar" {
                        return None;
                    }
                    root = true;
                } else if stack.len() == 1 && name == "toc" {
                    if toc {
                        return None;
                    }
                    toc = true;
                }
                stack.push((name.to_string(), Region::default()));
            }
            Event::Text(value) => {
                let (tag, ancestors) = stack.split_last_mut()?;
                if let Some((_, region)) = ancestors.last_mut() {
                    let field = match tag.0.as_str() {
                        "offset" => &mut region.offset,
                        "length" => &mut region.length,
                        "size" => &mut region.size,
                        _ => continue,
                    };
                    if field.replace(value.parse().ok()?).is_some() {
                        return None;
                    }
                }
            }
            Event::End(_) => {
                let (name, span) = stack.pop()?;
                let count = match name.as_str() {
                    "data" | "ea" => span.length?,
                    "checksum" => {
                        if checksum || stack.len() != 2 || algorithm == 0 {
                            return None;
                        }
                        checksum = true;
                        let n = span.size?;
                        if !matches!(
                            (algorithm, n),
                            (1, 20) | (2, 16) | (3, 1..=1024) | (4, 1..=1024)
                        ) {
                            return None;
                        }
                        n
                    }
                    "signature" | "x-signature" => span.size?,
                    _ if span.offset.is_some() => return None,
                    _ => continue,
                };
                if stack.get(1)?.0 != "toc" {
                    return None;
                }
                end = end.max(span.offset?.checked_add(count)?);
            }
            Event::Decl(_) | Event::Comment(_) | Event::GeneralRef(_) => {}
            Event::Eof => {
                return (root && toc && stack.is_empty() && checksum == (algorithm != 0))
                    .then_some(end);
            }
            _ => return None,
        }
    }
    None
}
