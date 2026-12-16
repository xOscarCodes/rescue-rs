//! Header decisions for incomplete images, archives, documents and databases.
//! See TestDisk file_{7z,bmp,gif,jpg,pdf,png,sql,zip}.c, GPL-2.0-or-later.
use super::{View, io, window};
use memchr::memmem::find;

pub(super) fn identify(
    v: &View<'_>,
    b: &[u8],
    enabled: impl Fn(&str) -> bool,
) -> io::Result<Option<(&'static str, &'static str)>> {
    let result = if b.starts_with(b"7z\xbc\xaf'\x1c") && enabled("7z") {
        let bound = 0x7000_0000_0000_0000;
        (b.len() >= 28
            && b[6] == 0
            && u64::from_le_bytes(b[12..20].try_into().unwrap()) <= bound
            && (1..=bound).contains(&u64::from_le_bytes(b[20..28].try_into().unwrap())))
        .then_some(("7z", "7z"))
    } else if b.starts_with(b"SQLite format 3\0") && enabled("sqlite") && b.len() >= 18 {
        let page = u16::from_be_bytes([b[16], b[17]]);
        (page == 1 || (page >= 512 && page.is_power_of_two())).then_some(("sqlite", "sqlite"))
    } else if b.starts_with(b"BM") && enabled("bmp") && b.len() >= 18 {
        let le = |p| u32::from_le_bytes(b[p..p + 4].try_into().unwrap());
        let size = le(2);
        let dib = le(14);
        (matches!(dib, 12 | 40 | 52 | 56 | 64 | 108 | 124)
            && le(6) == 0
            && size >= 65
            && le(10) < size
            && dib < size)
            .then_some(("bmp", "bmp"))
    } else if (b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a"))
        && enabled("gif")
        && b.len() >= 11
    {
        let palette = if b[10] & 0x80 != 0 {
            6 << (b[10] & 7)
        } else {
            0
        };
        let offset = 13 + palette;
        let mut marker = [0];
        if offset >= v.len() {
            return Ok(None);
        }
        v.read_at(offset, &mut marker)?;
        matches!(marker[0], 0x21 | 0x2c).then_some(("gif", "gif"))
    } else if b.starts_with(b"\xff\xd8\xff") && enabled("jpg") {
        jpeg(&window(v)?).then_some(("jpg", "jpg"))
    } else if b.get(2..8) == Some(b"NG\r\n\x1a\n") && enabled("png") {
        png(b).map(|ext| ("png", ext))
    } else if b.starts_with(b"%PDF-1") && enabled("pdf") && matches!(b.get(6), Some(32..=126)) {
        pdf(&window(v)?).map(|ext| ("pdf", ext))
    } else if b.starts_with(b"PK\x03\x04") && enabled("zip") {
        let mut data = window(v)?;
        if data.len() < 30 {
            data.resize(30, 0);
        }
        zip(&data).map(|ext| ("zip", ext))
    } else {
        None
    };
    Ok(result)
}

fn png(b: &[u8]) -> Option<&'static str> {
    let kind = b.get(12..16)?;
    if !kind.iter().all(u8::is_ascii_alphabetic) {
        return None;
    }
    match &b[..2] {
        b"\x8bJ" => Some("jng"),
        b"\x8aM" => Some("mng"),
        b"\x89P" if kind != b"IHDR" => Some("png"),
        b"\x89P" if b.len() >= 26 && b[16..20] != [0; 4] && b[20..24] != [0; 4] => matches!(
            (b[25], b[24]),
            (0 | 3, 1 | 2 | 4 | 8) | (0 | 2 | 4 | 6, 8 | 16)
        )
        .then_some("png"),
        _ => None,
    }
}

// Walk the same marker set up to SOS. A segment can extend beyond the
// 64 KiB callback window. Do not infer missing bytes from a short input.
fn jpeg(b: &[u8]) -> bool {
    let mut i = 2;
    while i + 4 < b.len() && b[i] == 0xff {
        let marker = b[i + 1];
        match marker {
            0xff => {
                i += 1;
                continue;
            }
            0xc0..=0xcf | 0xdb | 0xdd | 0xe0..=0xef | 0xfe => (),
            _ => break,
        }
        let size = 2 + usize::from(u16::from_be_bytes([b[i + 2], b[i + 3]]));
        if marker == 0xc4 {
            let mut table = i + 4;
            if size < 18 {
                return false;
            }
            while table < b.len() && table < i + size {
                if !matches!(b[table], 0..=3 | 0x10..=0x13) {
                    return false;
                }
                let counts = &b[table + 1..(table + 17).min(b.len())];
                let symbols = counts.iter().map(|&n| usize::from(n)).sum::<usize>();
                if symbols > 255 {
                    return false;
                }
                table += 17 + symbols;
            }
            if table > i + size {
                return false;
            }
        }
        i += size;
    }
    b.get(i..i + 2) == Some(b"\xff\xda")
        || (b.len() == 65536 && (i >= b.len() || (i + 1 == b.len() && b[i] == 0xff)))
}

fn pdf(b: &[u8]) -> Option<&'static str> {
    let first = &b[..b.len().min(512)];
    if let Some(i) = find(first, b"Linearized") {
        let dict = first[i + 10..].split(|&c| c == b'>').next()?;
        if let Some(j) = find(dict, b"/L") {
            let mut size = 0u64;
            for &c in dict[j + 2..]
                .iter()
                .skip_while(|&&c| matches!(c, b' ' | b'\t' | b'\r' | b'\n'))
            {
                if !c.is_ascii_digit() {
                    break;
                }
                size = size * 10 + u64::from(c - b'0');
                if size >= 1 << 41 {
                    return None;
                }
            }
        }
    }
    Some(if find(b, b"<</Illustrator ").is_some() {
        "ai"
    } else {
        "pdf"
    })
}

// Only the first local member participates in the ordinary ZIP header
// check. A later central directory can give a different checked subtype.
fn zip(b: &[u8]) -> Option<&'static str> {
    let header = b.first_chunk::<30>()?;
    let len = usize::from(u16::from_le_bytes([header[26], header[27]]));
    if !(1..=4096).contains(&len) || u16::from_le_bytes([header[4], header[5]]) < 10 {
        return None;
    }
    let Some(name) = b.get(30..30 + len) else {
        return Some("zip");
    };
    Some(match name {
        b"mimetype" if b[28..30] == [0; 2] => {
            let len = u32::from_le_bytes(header[18..22].try_into().unwrap()) as usize;
            let data = &b[38..];
            if len >= 19 && data.starts_with(b"application/x-krita") {
                "kra"
            } else if matches!(len, 20 | 22) && data.starts_with(b"application/epub+zip") {
                "epub"
            } else {
                match data.get(..len) {
                    Some(b"image/openraster") => "ora",
                    Some(b"application/vnd.sun.xml.calc") => "sxc",
                    Some(b"application/vnd.sun.xml.draw") => "sxd",
                    Some(b"application/vnd.sun.xml.impress") => "sxi",
                    Some(b"application/vnd.oasis.opendocument.text") => "odt",
                    Some(b"application/vnd.adobe.indesign-idml-package") => "indd",
                    Some(b"application/vnd.oasis.opendocument.graphics") => "odg",
                    Some(b"application/vnd.adobe.sparkler.project+dcxucf") => "xd",
                    Some(b"application/vnd.oasis.opendocument.spreadsheet") => "ods",
                    Some(b"application/vnd.oasis.opendocument.presentation") => "odp",
                    _ => "sxw",
                }
            }
        }
        b"[Content_Types].xml" => {
            if find(b, b"word/").is_some() {
                "docx"
            } else if find(&b[..b.len().min(2000)], b"xl/").is_some() {
                "xlsx"
            } else if find(b, b"ppt/").is_some() {
                "pptx"
            } else if find(b, b"visio/").is_some() {
                "vsdx"
            } else {
                "docx"
            }
        }
        b"Song.xml" => "xrns",
        b"Home" => "sh3d",
        b"project.json" => "sb3",
        b"Index/Document.iwa" => "numbers",
        _ => "zip",
    })
}
