//! Header and streaming checks from file_{aif,au,bz2,cab,djv,doc,flac,
//! ico,iso,mid,psb,psd,rar,tiff_be,tiff_le,xz}.c (GPL-2.0-or-later, see NOTICE).
use super::{Check, Reader, Signature, be16, be32, le16, le32, video};
use std::io;

pub(super) fn handles(sig: &Signature) -> bool {
    match sig.key.as_str() {
        "mp4" => sig.offset == 4,
        "tar" => sig.offset == 257,
        "iso" => sig.offset == 32768,
        "aif" | "au" | "bz2" | "cab" | "djv" | "doc" | "exr" | "flac" | "flv" | "ico" | "lz"
        | "lzo" | "mid" | "mkv" | "pcap" | "plist" | "psb" | "psd" | "rar" | "tif" | "xz" => {
            sig.offset == 0
        }
        _ => false,
    }
}

pub(super) fn header(key: &str, h: &[u8]) -> Option<(&'static str, Check)> {
    use Check::*;
    Some(match key {
        "aif" if h.len() >= 12 && be32(&h[4..]) >= 4 => {
            let ext = match &h[8..12] {
                b"AIFF" | b"AIFC" => "aif",
                b"ILBM" if h.get(12..16) == Some(b"BMHD") => "iff",
                _ => return None,
            };
            (ext, Size(8 + u64::from(be32(&h[4..]))))
        }
        "au" if h.len() >= 111
            && be32(&h[4..]) >= 24
            && (1..=27).contains(&be32(&h[12..]))
            && (1..=256).contains(&be32(&h[20..])) =>
        {
            let size = be32(&h[8..]);
            let end = u64::from(size) + u64::from(be32(&h[4..]));
            if end < 111 {
                return None;
            }
            (
                "au",
                if size == u32::MAX {
                    UntilNext
                } else {
                    Size(end)
                },
            )
        }
        "bz2" if h.len() >= 10 && h[3].is_ascii_digit() && &h[4..10] == b"1AY&SY" => {
            ("bz2", UntilNext)
        }
        "cab" if h.len() >= 36 && le16(&h[24..]) == 0x103 && le32(&h[8..]) >= 36 => {
            ("cab", Size(le32(&h[8..]).into()))
        }
        "djv" if h.len() >= 12 && (1..=(200 << 20) - 12).contains(&be32(&h[8..])) => {
            ("djv", Size(12 + u64::from(be32(&h[8..]))))
        }
        "doc" if h.len() >= 512 => (doc(h)?, UntilNext),
        "flac" if h.len() >= 8 && matches!(h[4], 0 | 0x80) => ("flac", Flac),
        "flv" if h.len() >= 9 && h[4] & 0xfa == 0 && be32(&h[5..]) >= 9 => {
            ("flv", Flv(be32(&h[5..])))
        }
        "ico" if h.len() >= 6 => ("ico", Size(ico(h)?)),
        "iso" if h.len() >= 512 => {
            let count = le32(&h[80..]);
            let unit = le16(&h[128..]);
            let size = u64::from(count) * u64::from(unit);
            if count != be32(&h[84..]) || unit != be16(&h[130..]) {
                ("iso", UntilNext)
            } else if size < 32768 + 512 {
                return None;
            } else {
                ("iso", Size(size))
            }
        }
        "mid"
            if h.len() >= 14 && be32(&h[4..]) == 6 && be16(&h[8..]) <= 2 && be16(&h[10..]) != 0 =>
        {
            ("mid", Midi)
        }
        "mkv" => return video::mkv(h),
        "mp4" => return video::mov_header(h),
        "psb" | "psd" if h.len() >= 70 => {
            let max = if key == "psb" { 300000 } else { 30000 };
            if !(1..=56).contains(&be16(&h[12..]))
                || !(1..=max).contains(&be32(&h[14..]))
                || !(1..=max).contains(&be32(&h[18..]))
                || !matches!(be16(&h[22..]), 1 | 8 | 16 | 32)
            {
                return None;
            }
            if key == "psb" {
                ("psb", Photoshop(true))
            } else {
                ("psd", Photoshop(false))
            }
        }
        "rar" if h.len() >= 70 || (h.len() >= 60 && h[6] == 1) => ("rar", UntilNext),
        "tif" if h.len() >= 8 => (tiff(h)?, UntilNext),
        "xz" if h.len() >= 9 => ("xz", UntilNext),
        _ => return None,
    })
}

fn ico(h: &[u8]) -> Option<u64> {
    let count = le16(&h[4..]);
    // The C registration covers exactly one through nine images.
    if !(1..=9).contains(&count) {
        return None;
    }
    let table = 6 + usize::from(count) * 16;
    let mut end = 0;
    for entry in h.get(6..table)?.as_chunks::<16>().0 {
        let size = le32(&entry[8..]);
        let offset = le32(&entry[12..]);
        if entry[0] != entry[1]
            || !matches!(entry[0], 0 | 16 | 24 | 32 | 48 | 64 | 128)
            || !matches!(entry[3], 0 | 255)
            || le16(&entry[4..]) > 1
            || !matches!(le16(&entry[6..]), 0 | 1 | 4 | 8 | 16 | 24 | 32)
            || size == 0
            || offset < table as u32
        {
            return None;
        }
        end = end.max(u64::from(offset) + u64::from(size));
    }
    Some(end)
}

pub(super) fn midi(r: &mut Reader<'_>) -> io::Result<u64> {
    let mut pos = 14u64;
    while pos + 8 < r.len as u64 {
        let h = r.bytes(pos as usize, 8)?;
        if !h.starts_with(b"MTrk") {
            return Ok(pos + 9);
        }
        pos += 8 + u64::from(be32(&h[4..]));
    }
    Ok(r.len as u64)
}

// The two Photoshop readers only raise DC_ERROR for a short nonzero
// color-mode section. PSB can also stop on an oversized layer length.
pub(super) fn photoshop(r: &mut Reader<'_>, large: bool) -> io::Result<u64> {
    let size = be32(r.bytes(26, 4)?);
    if (1..4).contains(&size) {
        return Ok(0);
    }
    let mut pos = 30 + u64::from(size);
    if large && pos + 4 < r.len as u64 {
        pos += 4 + u64::from(be32(r.bytes(pos as usize, 4)?));
        if pos + 8 < r.len as u64
            && u64::from_be_bytes(r.bytes(pos as usize, 8)?.try_into().unwrap()) >= 1 << 41
        {
            return Ok(pos + 9);
        }
    }
    Ok(r.len as u64)
}

// Inspect only the header window. As in the C header callback, an IFD
// outside that window is inconclusive and does not invalidate the TIFF.
fn tiff(h: &[u8]) -> Option<&'static str> {
    let little = h[0] == b'I';
    let u16_at = if little { le16 } else { be16 };
    let u32_at = if little { le32 } else { be32 };
    let first = u32_at(&h[4..]) as usize;
    if first < 8 {
        return None;
    }
    if little && h.get(8..11) == Some(b"CR\x02") {
        return Some("cr2");
    }
    let directory = |pos: usize| {
        let dir = h.get(pos..)?;
        let count = u16_at(dir.get(..2)?) as usize;
        Some((&dir[2..], count))
    };
    let value = |pos: usize, tag: u16| {
        let (data, count) = directory(pos)?;
        let field = data
            .as_chunks::<12>()
            .0
            .iter()
            .take(count)
            .find(|entry| u16_at(*entry) == tag)?;
        Some(u32_at(&field[8..]) as usize).filter(|&n| n != 0)
    };
    let next = directory(first).and_then(|(data, count)| {
        let off = count * 12;
        Some(u32_at(data.get(off..off + 4)?) as usize).filter(|&n| n != 0)
    });
    let lookup = |tag| {
        value(first, tag)
            .or_else(|| value(value(first, 0x8769)?, tag))
            .or_else(|| value(next?, tag))
    };
    if lookup(0xc612).is_some() {
        return Some("dng");
    }
    let make = lookup(0x010f)
        .and_then(|pos| h.get(pos..))
        .unwrap_or_default();
    Some(match make {
        _ if make.starts_with(b"NIKON CORPORATION\0") => "nef",
        _ if little && make.starts_with(b"SONY\0") => "sr2",
        _ if little && make.starts_with(b"SONY ") => "arw",
        _ if !little && make.starts_with(b"Kodak\0") => "dcr",
        _ if !little
            && (make.starts_with(b"PENTAX Corporation \0")
                || make.starts_with(b"PENTAX             \0")) =>
        {
            "pef"
        }
        _ => "tif",
    })
}

fn doc(h: &[u8]) -> Option<&'static str> {
    let version = le16(&h[26..]);
    let shift = le16(&h[30..]);
    let dirs = le32(&h[40..]);
    let fat = le32(&h[44..]);
    let extra = le32(&h[72..]);
    if le16(&h[28..]) != 0xfffe
        || le16(&h[32..]) != 6
        || h[34..40] != [0; 6]
        || !matches!((version, shift), (3, 9) | (4, 12))
        || (version == 3) != (dirs == 0)
        || extra > 50
        || !(1..=109 + extra * ((1 << shift) / 4 - 1)).contains(&fat)
    {
        return None;
    }
    // Common first-directory names. The full FAT and stream validation
    // belongs to the normal OLE reader.
    let first = (u64::from(le32(&h[48..])) + 1) << shift;
    if first < h.len() as u64 {
        for entry in h[first as usize..]
            .as_chunks::<128>()
            .0
            .iter()
            .take((1 << shift) / 128)
        {
            if entry[66] == 2 {
                for (name, ext) in [
                    ("WordDocument", "doc"),
                    ("Book", "xls"),
                    ("Workbook", "xls"),
                    ("PowerPoint Document", "ppt"),
                ] {
                    if entry[..64]
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .copied()
                        .map(u16::from_le_bytes)
                        .take_while(|&n| n != 0)
                        .eq(name.encode_utf16())
                    {
                        return Some(ext);
                    }
                }
            }
        }
    }
    for (keyword, ext) in [
        ("WordDocument", "doc"),
        ("StarDraw", "sda"),
        ("StarCalc", "sdc"),
        ("StarImpress", "sdd"),
        ("Worksheet", "xls"),
        ("Book", "xls"),
        ("Workbook", "xls"),
        ("Calc", "xls"),
        ("Power", "ppt"),
        ("AccessObjSiteData", "mdb"),
        ("Visio", "vsd"),
        ("SfxDocument", "sdw"),
        ("CPicPage", "fla"),
        ("Microsoft Publisher", "pub"),
        ("Microsoft Works Database", "wdb"),
        ("MSWorksDBDoc", "wdb"),
        ("MetaStock", "mws"),
    ] {
        if memchr::memmem::find(h, keyword.as_bytes()).is_some() {
            return Some(ext);
        }
    }
    Some("doc")
}
