//! Additional opt-in PhotoRec end checks from file_amr.c, file_evt.c,
//! file_iso.c, file_jks.c, file_jsonlz4.c, file_rar.c, file_rm.c,
//! file_txt.c and file_xz.c (GPL-2.0-or-later, see NOTICE).
//! A match here is always an estimate. The scanner rechecks it against any
//! intervening header before publishing and never fills missing bytes.
use super::{BLOCK, CHUNK, Extent, Integrity, Reader, Signature, View, io};

pub(super) fn handles(key: &str) -> bool {
    matches!(
        key,
        "amr" | "evt" | "iso" | "jks" | "jsonlz4" | "rar" | "rm" | "xz"
    )
}

fn result(ext: &str, n: usize) -> Option<Extent> {
    (n > 0).then(|| Extent {
        extension: ext.into(),
        size: n as u64,
        integrity: Integrity::Estimated,
    })
}

pub(super) fn probe(sig: &Signature, v: &View<'_>) -> io::Result<Option<Extent>> {
    let mut r = Reader::new(v);
    let n = r.len;
    let key = sig.key.as_str();
    let start = if key == "iso" { 32768 } else { 0 };
    if sig.offset != start || n < start + sig.magic.len() {
        return Ok(None);
    }
    let h = r.bytes(start, (n - start).min(BLOCK))?;
    if !h.starts_with(&sig.magic) {
        return Ok(None);
    }
    let size = match key {
        "amr" if h.starts_with(b"#!AMR\n") && n >= 10 => {
            let mut pos = 6;
            const LENGTHS: [usize; 8] = [13, 14, 16, 18, 20, 21, 27, 32];
            while pos + 4 <= n {
                let f = r.bytes(pos, 4)?;
                if f[0] & 0x83 != 0 || f == [0; 4] {
                    break;
                }
                pos += LENGTHS[usize::from((f[0] >> 3) & 7)];
            }
            if pos == 6 || pos > n {
                return Ok(None);
            }
            pos
        }
        "evt"
            if h.starts_with(b"0\0\0\0LfLe")
                && n >= 52
                && u32::from_le_bytes(h[48..52].try_into().unwrap()) >= 8 =>
        {
            let mut pos = 48;
            while n - pos >= 8 {
                let bytes = r.bytes(pos, 8)?;
                let tag = &bytes[4..];
                if tag != b"LfLe"
                    && !(matches!(tag[0], 0x11 | 0x22 | 0x33 | 0x44) && tag == [tag[0]; 4])
                {
                    break;
                }
                let size = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
                if size < 8 {
                    break;
                }
                if size > n - pos {
                    return Ok(None);
                }
                pos += size;
            }
            pos
        }
        "iso" if h.starts_with(b"\x01CD001") && h.len() == 512 => {
            // The C callback falls back to the next header only when
            // the two endian copies of the volume geometry disagree.
            let sectors = u32::from_le_bytes(h[80..84].try_into().unwrap());
            let unit = u16::from_le_bytes(h[128..130].try_into().unwrap());
            if sectors.to_be_bytes() == h[84..88] && unit.to_be_bytes() == h[130..132] {
                return Ok(None);
            }
            n
        }
        "jks" if h.starts_with(b"\xfe\xed\xfe\xed\0\0\0\x02") && n >= 26 && h[8..12] != [0; 4] => n,
        "jsonlz4" if h.starts_with(b"mozLz40\0") && n >= 12 => {
            // file_check_size_max caps by the uncompressed size.
            let cap = u32::from_le_bytes(h[8..12].try_into().unwrap()) as usize;
            if cap < 12 {
                return Ok(None);
            }
            n.min(cap)
        }
        // Password protected RAR headers bypass the usual trailing marker check.
        "rar" if h.starts_with(b"Rar!\x1a\x07\0") && n >= 70 && h[10] & 128 != 0 => n,
        "rar" if h.starts_with(b"Rar!\x1a\x07\x01\0") && n >= 60 && h[10] & 128 != 0 => n,
        "rm" if h.starts_with(b".RMF\0\0\0\x12\0")
            && n >= 18
            && u32::from_be_bytes(h[14..18].try_into().unwrap()) >= 3 =>
        {
            n
        }
        "xz" if h.starts_with(b"\xfd7zXZ\0\0") && n >= 9 => {
            let end = footer(&mut r, n, b"YZ")?;
            if end < 9 {
                return Ok(None);
            }
            end
        }
        _ => return Ok(None),
    };
    Ok(result(key, size))
}

fn footer(r: &mut Reader<'_>, mut end: usize, needle: &[u8]) -> io::Result<usize> {
    while end >= needle.len() {
        let start = end.saturating_sub(CHUNK);
        if let Some(at) = memchr::memmem::rfind(r.bytes(start, end - start)?, needle) {
            return Ok(start + at + needle.len());
        }
        if start == 0 {
            break;
        }
        end = start + needle.len() - 1;
    }
    Ok(0)
}

pub(super) fn text(magic: &[u8], r: &mut Reader<'_>) -> io::Result<Option<Extent>> {
    let n = r.len;
    let h = r.bytes(0, n.min(BLOCK))?;
    let ext = match magic {
        b"BEGIN:VCALENDAR" if n > 15 && h[15] != 0 => "ics",
        b"Message-ID: " | b"MIME-Version:" | b"Received: from " | b"Reply-To: "
        | b"Return-path: " | b"Return-Path: " | b"From - "
            if n >= 64 && !h[..64].contains(&0) =>
        {
            "mbox"
        }
        b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"" if n > 35 && h[35] != 0 => "xmp",
        b"<?xml version=" | b"\xef\xbb\xbf<?xml version=" => {
            // file_check_xml looks for the last closing angle bracket in
            // the collected blocks. This does not validate XML syntax.
            let run = r.text(false)?;
            let end = (run / BLOCK * BLOCK + BLOCK).min(n);
            let mut at = footer(r, end, b">")?;
            if at <= magic.len() {
                return Ok(None);
            }
            let tail = r.bytes(at, (end - at).min(2))?;
            at += if tail.starts_with(b"\r\n") {
                2
            } else {
                usize::from(matches!(tail.first(), Some(b'\r' | b'\n')))
            };
            return Ok(result("xml", at));
        }
        _ => return Ok(None),
    };
    Ok(result(ext, r.text(false)?))
}
