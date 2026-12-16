//! XML text streams and the distinct Symantec GETRS container.
use super::{ESTIMATE_LIMIT, Integrity, Probe, View, result};
use quick_xml::{Reader, events::Event};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};

pub(super) fn symantec(v: &View<'_>) -> Probe {
    // The UTF-16 preamble describes an encrypted payload. It is not the
    // payload's length, and the end of the XML is not an end-of-file marker.
    const HEADER: &str =
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?><!--GETRSFileHeaderSize=0x000008";
    if v.len() < 512 {
        return Ok(None);
    }
    let mut b = [0; HEADER.len() * 2];
    v.read_at(0, &mut b)?;
    if !b
        .iter()
        .copied()
        .eq(HEADER.encode_utf16().flat_map(u16::to_le_bytes))
    {
        return Ok(None);
    }
    result(v, "xml", v.len().min(ESTIMATE_LIMIT), Integrity::Estimated)
}

fn subtype(tag: &str, start: &str) -> &'static str {
    match tag.to_ascii_lowercase().as_str() {
        "grisbi" => "gsb",
        "collection" if start.to_ascii_lowercase().contains("type=\"gc") => "gcs",
        "html" => "html",
        "svg" => "svg",
        "cdxml" => "cdxml",
        "plist" => "plist",
        "gpx" => "gpx",
        "premieredata" => "prproj",
        n if n.starts_with("scribus") => "sla",
        "fictionbook" => "fb2",
        "office:document" => "fods",
        "archive" => "ghx",
        "smil" => "smil",
        "backupmeta" => "vbm",
        "x:xmpmeta" => "xmp",
        "qgis" => "qgs",
        "fotobook" => "mcf",
        _ => "xml",
    }
}

// Read one root only. Never resolve entities, expand DTDs or follow paths.
fn parse(r: impl BufRead) -> io::Result<Option<(&'static str, u64)>> {
    let mut parser = Reader::from_reader(r);
    parser.config_mut().check_comments = true;
    let mut buf = Vec::new();
    let mut depth = 0u16;
    let mut extension = "xml";
    let mut version = false;
    let mut first = true;
    let mut doctype = false;
    loop {
        buf.clear();
        let ev = match parser.read_event_into(&mut buf) {
            Ok(ev) => ev,
            Err(quick_xml::Error::Io(e)) => return Err(io::Error::new(e.kind(), e)),
            Err(_) => return Ok(None),
        };
        if ev
            .as_bytes()
            .iter()
            .any(|&c| c < b' ' && !matches!(c, b'\r' | b'\n' | b'\t'))
        {
            return Ok(None);
        }
        match &ev {
            Event::Decl(d) if first && d.version().is_ok_and(|s| matches!(&*s, "1.0" | "1.1")) => {}
            Event::DocType(_) if depth == 0 && !doctype => doctype = true,
            Event::Decl(_) | Event::DocType(_) | Event::Eof => return Ok(None),
            Event::Start(s) | Event::Empty(s) => {
                let name = s.name().0;
                if depth >= 512
                    || name.len() > 1024
                    || !name.starts_with(|c: char| c.is_alphabetic() || matches!(c, '_' | ':'))
                    || !name
                        .chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | ':'))
                    || s.attributes().with_checks(false).any(|a| a.is_err())
                {
                    return Ok(None);
                }
                if depth == 0 {
                    extension = subtype(name, s);
                }
                version = name.eq_ignore_ascii_case("version");
                if matches!(ev, Event::Start(_)) {
                    depth += 1;
                } else if depth == 0 {
                    break;
                }
            }
            Event::End(_) => {
                if depth == 0 {
                    return Ok(None);
                }
                depth -= 1;
                if depth == 0 {
                    break;
                }
                version = false;
            }
            Event::Text(t) if depth == 0 && !t.trim().is_empty() => return Ok(None),
            Event::Text(t) if version && extension == "xml" && t.starts_with("QBFSD") => {
                extension = "fst"
            }
            Event::CData(_) | Event::GeneralRef(_) if depth == 0 => return Ok(None),
            _ => {}
        }
        first = false;
    }
    Ok(Some((extension, parser.buffer_position())))
}

// Keep at most one transcoded block in addition to the XML event.
// The original end offset is needed for carving, even when surrogate
// pairs straddle reads or the XML reader looks beyond the closing tag.
struct Utf16<'a, 'v> {
    v: &'a View<'v>,
    start: u64,
    block: String,
    consumed: usize,
    eof: bool,
}

impl Utf16<'_, '_> {
    fn offset(&self) -> Option<u64> {
        Some(self.start + self.block.get(..self.consumed)?.encode_utf16().count() as u64 * 2)
    }
}

impl BufRead for Utf16<'_, '_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.consumed == self.block.len() && !self.eof {
            self.start += self.block.encode_utf16().count() as u64 * 2;
            self.block.clear();
            self.consumed = 0;
            let mut buf = [0; 2048];
            let n =
                (self.v.len().min(ESTIMATE_LIMIT) - self.start).min(buf.len() as u64) as usize & !1;
            self.v.read_at(self.start, &mut buf[..n])?;
            let mut pairs = buf[..n].as_chunks::<2>().0;
            // Defer a split surrogate pair until the following window.
            if n == buf.len() && pairs.last().is_some_and(|p| (0xd8..=0xdb).contains(&p[1])) {
                pairs = &pairs[..pairs.len() - 1];
            }
            for decoded in char::decode_utf16(pairs.iter().copied().map(u16::from_le_bytes)) {
                match decoded {
                    Ok('\0') | Err(_) => {
                        self.eof = true;
                        break;
                    }
                    Ok(c) => self.block.push(c),
                }
            }
            self.eof |= n < buf.len();
        }
        Ok(&self.block.as_bytes()[self.consumed..])
    }

    fn consume(&mut self, amt: usize) {
        self.consumed += amt;
    }
}

impl Read for Utf16<'_, '_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = self.fill_buf()?.read(out)?;
        self.consume(n);
        Ok(n)
    }
}

pub(super) fn probe(v: &View<'_>, prefix: &[u8]) -> Probe {
    let (extension, mut size, unit) = if prefix.starts_with(&[0xff, 0xfe]) {
        let mut r = Utf16 {
            v,
            start: 2,
            block: String::new(),
            consumed: 0,
            eof: false,
        };
        let Some((ext, _)) = parse(&mut r)? else {
            return Ok(None);
        };
        let Some(size) = r.offset() else {
            return Ok(None);
        };
        (ext, size, 2)
    } else {
        let skip = if prefix.starts_with(&[0xef, 0xbb, 0xbf]) {
            3
        } else {
            0
        };
        let mut reader = v.clone();
        reader.seek(SeekFrom::Start(skip))?;
        let Some((ext, end)) = parse(BufReader::with_capacity(2048, reader.take(ESTIMATE_LIMIT)))?
        else {
            return Ok(None);
        };
        (ext, end + skip, 1)
    };
    let mut tail = [0; 4];
    let n = (v.len() - size).min(tail.len() as u64) as usize;
    v.read_at(size, &mut tail[..n])?;
    if unit == 2 && tail.starts_with(b"\r\0\n\0") && n == 4 {
        size += 4;
    } else if unit == 1 && tail.starts_with(b"\r\n") {
        size += 2;
    } else if n >= unit && matches!(tail[0], b'\r' | b'\n') && (unit == 1 || tail[1] == 0) {
        size += unit as u64;
    }
    result(v, extension, size, Integrity::Structural)
}
