//! Plain header checks from TestDisk file_{aif,asf,au,bz2,dpx,ico,mkv,mov,
//! mp3,pcx,riff,tiff_be,tiff_le,txt,wv}.c (GPL-2.0-or-later, see NOTICE).
use super::{View, io, prefix, window};

pub(super) fn identify(
    v: &View<'_>,
    b: &[u8],
    enabled: impl Fn(&str) -> bool,
) -> io::Result<Option<(&'static str, &'static str)>> {
    let result = match b {
        [b'B', b'Z', b'h', b'0'..=b'9', rest @ ..]
            if enabled("bz2") && rest.starts_with(b"1AY&SY") =>
        {
            Some(("bz2", "bz2"))
        }
        [b'I', b'D', b'3', 2..=4, 0, ..] if enabled("mp3") => Some(("mp3", "mp3")),
        _ if b.starts_with(b"{\\rtf")
            && enabled("tx?")
            && b.get(..16).is_some_and(|h| !h.contains(&0)) =>
        {
            Some(("fasttxt", "rtf"))
        }
        _ if b.starts_with(b"FORM") && enabled("aif") && b.len() >= 12 && be32(b, 4) >= 4 => {
            match &b[8..12] {
                b"AIFF" | b"AIFC" => Some(("aif", "aif")),
                b"ILBM" if b.get(12..16) == Some(b"BMHD") => Some(("aif", "iff")),
                _ => None,
            }
        }
        _ if b.starts_with(b".snd") && enabled("au") && b.len() >= 24 => {
            let offset = be32(b, 4);
            (offset >= 24
                && (1..=27).contains(&be32(b, 12))
                && (1..=256).contains(&be32(b, 20))
                && u64::from(offset) + u64::from(be32(b, 8)) >= 111)
                .then_some(("au", "au"))
        }
        _ if b.starts_with(b"wvpk") && enabled("wv") && b.len() >= 20 => {
            (le32(b, 4) >= 24 && le32(b, 16) == 0).then_some(("wv", "wv"))
        }
        _ if (b.starts_with(b"SDPX") || b.starts_with(b"XPDS"))
            && enabled("dpx")
            && b.len() >= 20 =>
        {
            dpx(b).then_some(("dpx", "dpx"))
        }
        _ if b.starts_with(b"RIFF") && enabled("riff") && b.len() >= 12 => {
            riff(b).map(|ext| ("riff", ext))
        }
        _ if b.starts_with(b"RIFX") && enabled("riff") && b.get(8..12) == Some(b"Egg!") => {
            Some(("riff", "aep"))
        }
        [0, 0, 1, 0, 1..=9, 0, ..] if enabled("ico") => {
            ico(&prefix::<150>(v)?).then_some(("ico", "ico"))
        }
        [10, 0 | 2..=5, 0..=1, 1 | 4 | 8 | 24, ..] if enabled("pcx") => {
            // file_pcx.c's packed layout has just one DPI word before the palette.
            let h = prefix::<126>(v)?;
            (le16(&h, 4) <= le16(&h, 8)
                && le16(&h, 6) <= le16(&h, 10)
                && h[62] == 0
                && le16(&h, 64) > 0
                && h[64] & 1 == 0
                && h[70..72] == [0; 2]
                && h[124..] == [0; 2])
                .then_some(("pcx", "pcx"))
        }
        _ if b.starts_with(b"\x1aE\xdf\xa3") && enabled("mkv") => {
            mkv(&padded(v)?).map(|ext| ("mkv", ext))
        }
        _ if b.starts_with(b"\x30\x26\xb2\x75\x8e\x66\xcf\x11\xa6\xd9\0\xaa\0\x62\xce\x6c")
            && enabled("asf") =>
        {
            asf(&padded(v)?).map(|ext| ("asf", ext))
        }
        _ if (b.starts_with(b"II*\0") || b.starts_with(b"MM\0*"))
            && enabled("tif")
            && b.len() >= 8 =>
        {
            tiff(&padded(v)?).map(|ext| ("tif", ext))
        }
        _ if matches!(
            b.get(4..8),
            Some(
                b"cmov"
                    | b"cmvd"
                    | b"dcom"
                    | b"free"
                    | b"ftyp"
                    | b"jp2h"
                    | b"mdat"
                    | b"mdia"
                    | b"moov"
                    | b"PICT"
                    | b"pnot"
                    | b"skip"
                    | b"stbl"
                    | b"trak"
                    | b"wide"
                    | b"jP  "
            )
        ) && enabled("mov") =>
        {
            mov(&window(v)?).map(|ext| ("mp4", ext))
        }
        // The separate mov/mdat selector enables only this atom. It
        // shares the ordinary MOV callback and extension in fidentify.
        _ if b.get(4..8) == Some(b"mdat") && enabled("mov/mdat") => {
            mov(&window(v)?).map(|ext| ("mdat", ext))
        }
        _ => None,
    };
    Ok(result)
}

// Callers first bound the fixed record containing each field.
fn le16(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes(b[i..i + 2].try_into().unwrap())
}
fn le32(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
fn be32(b: &[u8], i: usize) -> u32 {
    u32::from_be_bytes(b[i..i + 4].try_into().unwrap())
}
fn le64(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}

// Both registrations read file_size as big endian.
pub(super) fn dpx(b: &[u8]) -> bool {
    b[8..16] == *b"V1.0\0\0\0\0" && be32(b, 16) >= 768
}

fn ico(b: &[u8]) -> bool {
    let end = 6 + 16 * usize::from(b[4]);
    b.get(6..end).is_some_and(|directory| {
        directory.as_chunks::<16>().0.iter().all(|e| {
            matches!(e[3], 0 | 255)
                && le16(e, 4) <= 1
                && e[0] == e[1]
                && matches!(e[0], 0 | 16 | 24 | 32 | 48 | 64 | 128)
                && matches!(le16(e, 6), 0 | 1 | 4 | 8 | 16 | 24 | 32)
                && le32(e, 8) > 0
                && le32(e, 12) >= end as u32
        })
    })
}

fn riff(b: &[u8]) -> Option<&'static str> {
    if !b[8..11].iter().all(u8::is_ascii_uppercase) || !matches!(b[11],b'A'..=b'Z'|b'0'..=b'9'|b' ')
    {
        return None;
    }
    let size = le32(b, 4);
    Some(match &b[8..12] {
        b"NUND" => "cpr",
        b"ACON" => return (size >= 12).then_some("ani"),
        b"AVI " => "avi",
        _ if size < 4 => return None,
        b"CDDA" => "cda",
        [b'C', b'D', b'R', _] => "cdr",
        b"WAVE" | b"RMP3" => "wav",
        b"RMID" => "mid",
        b"IDF " if b.get(12..16) == Some(b"LIST") => "idf",
        b"AGNX" => "agn",
        b"MDLX" => "mdl",
        b"QLCM" => "qcp",
        b"WEBP" => "webp",
        _ => "avi",
    })
}

fn mov(mut b: &[u8]) -> Option<&'static str> {
    while b.len() >= 8 {
        let size = match be32(b, 0) {
            1 => {
                let n = u64::from_be_bytes(*b.get(8..)?.first_chunk::<8>()?);
                if !(16..1 << 47).contains(&n) {
                    return None;
                }
                n
            }
            n if n >= 8 => u64::from(n),
            _ => return None,
        };
        match &b[4..8] {
            b"pnot" => return (size == 20).then_some("mov"),
            b"wide" => return (size == 8).then_some("mov"),
            b"moov" => return (size <= 1 << 24).then_some("mov"),
            b"mdat" => return (!b.starts_with(b"der.mdat\" anim=\"")).then_some("mov"),
            b"ftyp" => {
                if !(20..=256).contains(&size) || size % 4 != 0 {
                    return None;
                }
                match b.get(8..12)? {
                    b"isom"
                    | b"mp41"
                    | b"mp42"
                    | b"mmp4"
                    | b"XAVC"
                    | [b'M', b'4', b'B' | b'P', _] => return Some("mp4"),
                    b"M4A " => return Some("m4a"),
                    [b'3', b'g', b'p', _] => return Some("3gp"),
                    [b'3', b'g', b'2', _] => return Some("3g2"),
                    b"heic" => return Some("heic"),
                    b"jp2 " => return Some("jp2"),
                    b"qt  " => return Some("mov"),
                    b"crx " => return Some("cr3"),
                    _ => (),
                }
            }
            _ => (),
        }
        b = b.get(usize::try_from(size).ok()?..)?;
    }
    None
}

// Read an EBML variable-length integer, stripping its width marker.
fn vint(b: &[u8]) -> Option<(usize, u64)> {
    let first = *b.first()?;
    if first == 0 {
        return None;
    }
    let width = 1 + first.leading_zeros() as usize;
    let initial = u64::from(first ^ (0x80 >> (width - 1)));
    Some((
        width,
        b.get(1..width)?
            .iter()
            .fold(initial, |n, &c| (n << 8) | u64::from(c)),
    ))
}

fn padded(v: &View<'_>) -> io::Result<Vec<u8>> {
    let mut data = window(v)?;
    data.resize(65536, 0);
    Ok(data)
}

fn ebml_header(b: &[u8]) -> Option<(&[u8], bool)> {
    let (w, n) = vint(&b[4..])?;
    let (header, segment) = b[4 + w..].split_at_checked(usize::try_from(n).ok()?)?;
    let (width, size) = vint(segment.strip_prefix(b"\x18\x53\x80\x67")?)?;
    Some((header, size == 0 || size == (1 << (7 * width)) - 1))
}

pub(super) fn unsized_segment(v: &View<'_>) -> io::Result<bool> {
    Ok(ebml_header(&padded(v)?).is_some_and(|(_, unsized_segment)| unsized_segment))
}

fn mkv(b: &[u8]) -> Option<&'static str> {
    let (mut header, _) = ebml_header(b)?;
    while !header.is_empty() {
        let (id, _) = vint(header)?;
        let (w, n) = vint(&header[id..])?;
        let (value, rest) = header[id + w..].split_at_checked(usize::try_from(n).ok()?)?;
        if &header[..id] == b"\x42\x82" {
            return Some(match value {
                b"matroska" | b"matroska\0" => "mkv",
                b"webm" | b"webm\0" => "webm",
                _ => "ebml",
            });
        }
        header = rest;
    }
    None
}

fn asf(b: &[u8]) -> Option<&'static str> {
    let h = b.first_chunk::<30>()?;
    let count = le32(h, 24);
    if !(30..(1 << 41) - 1).contains(&le64(h, 16)) || count < 4 {
        return None;
    }
    let (mut offset, mut size, mut ext) = (30u64, 0, "asf");
    for _ in 0..count {
        if offset + 40 >= 65536 {
            break;
        }
        let obj = b.get(offset as usize..)?;
        let len = le64(obj.first_chunk::<24>()?, 16);
        if !(24..=1 << 63).contains(&len) {
            return None;
        }
        match &obj[..16] {
            b"\xa1\xdc\xab\x8c\x47\xa9\xcf\x11\x8e\xe4\x00\xc0\x0c\x20\x53\x65" => {
                size = le64(obj.first_chunk::<48>()?, 40);
                if len < 40 || size < 86 {
                    return None;
                }
            }
            b"\x91\x07\xdc\xb7\xb7\xa9\xcf\x11\x8e\xe6\x00\xc0\x0c\x20\x53\x65" => {
                if len < 40 {
                    return None;
                }
                ext = match obj.get(24..40)? {
                    b"\x40\x9e\x69\xf8\x4d\x5b\xcf\x11\xa8\xfd\x00\x80\x5f\x5c\x44\x2b" => "wma",
                    b"\xc0\xef\x19\xbc\x4d\x5b\xcf\x11\xa8\xfd\x00\x80\x5f\x5c\x44\x2b" => "wmv",
                    _ => ext,
                };
            }
            _ => (),
        }
        offset += len;
    }
    (size == 0 || size >= offset).then_some(ext)
}

fn tiff(b: &[u8]) -> Option<&'static str> {
    let little = b[0] == b'I';
    let word = if little { le32 } else { be32 };
    let short = |h: &[u8]| {
        if little {
            le16(h, 0)
        } else {
            u16::from_be_bytes([h[0], h[1]])
        }
    };
    let first = word(b, 4) as usize;
    if first < 8 {
        return None;
    }
    if little && b.get(8..11) == Some(b"CR\x02") {
        return Some("cr2");
    }
    // Search IFD0, its Exif directory and IFD1. No recursive pointer traversal.
    let mut dirs = [first, 0, 0];
    let mut make = None;
    for i in 0..3 {
        if dirs[i] == 0 {
            continue;
        }
        let Some(dir) = b.get(dirs[i]..).filter(|s| s.len() >= 2) else {
            continue;
        };
        let count = usize::from(short(dir));
        for entry in dir[2..].as_chunks::<12>().0.iter().take(count) {
            let value = word(entry, 8) as usize;
            if value == 0 {
                continue;
            }
            match short(entry) {
                50706 => return Some("dng"),
                271 if make.is_none() => make = Some(value),
                34665 if i == 0 => dirs[1] = value,
                _ => (),
            }
        }
        if i == 0 && dir.len() >= 6 + count * 12 {
            dirs[2] = word(dir, 2 + count * 12) as usize;
        }
    }
    let name = make.and_then(|p| b.get(p..)).unwrap_or_default();
    Some(if name.starts_with(b"NIKON CORPORATION\0") {
        "nef"
    } else if little && name.starts_with(b"SONY\0") {
        "sr2"
    } else if little && name.starts_with(b"SONY ") {
        "arw"
    } else if !little && name.starts_with(b"Kodak\0") {
        "dcr"
    } else if !little
        && (name.starts_with(b"PENTAX Corporation \0")
            || name.starts_with(b"PENTAX             \0"))
    {
        "pef"
    } else {
        "tif"
    })
}
