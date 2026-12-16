//! fidentify header callbacks. Ported from the corresponding TestDisk
//! file_*.c readers and file_txt.c (GPL-2.0-or-later, see NOTICE).
mod common;
mod media;
mod partial;
use super::FileLabel;
use crate::View;
use std::io;

// For these registrations the C header callback always accepts at byte zero.
// Any validation of a payload, minimum size or footer happens later. In
// particular, WinZip's spanning marker is distinct from a ZIP local header.
const PREFIXES: &[(&str, &[u8])] = &[
    ("dxf", b"  0\nSECTION"),
    ("dxf", b"  0\r\nSECTION"),
    ("dxf", b"999\ndxflib"),
    ("dxf", b"999\r\ndxflib"),
    ("gp2", b"GOBE SCOTT/01/02DOC!"),
    ("hr9", b"\xc0\xde\xca\xfe\0\0\0\0Heredis\x99 "),
    ("lso", b"\x13G\xc0\xab\x17\x05\x15\0\x03\0$\0$\0"),
    ("mfa", b"MMF2\x04\0\0\0"),
    ("mfg", b"#UGC:2 MFG_ASSEM"),
    ("mus", b"ENIGMA BINARY FILE"),
    ("orf", b"IIRO\x08\0\0\0"),
    ("prt", b"#UGC:2 PART "),
    ("pzf", b"PCFFGRA4"),
    ("rar", b"Rar!\x1a\x07\0"),
    ("rar", b"Rar!\x1a\x07\x01\0"),
    ("snag", b"\xcbTSCSNAG"),
    ("spf", b"SPFI\0\x02\0\0A\0\0\0"),
    ("vfb", b"\x1aWLF10\x03\0"),
    (
        "vmg",
        b"B\0E\0G\0I\0N\0:\0V\0M\0S\0G\0\n\0V\0E\0R\0S\0I\0O\0N\0:\x001\0",
    ),
    ("xm", b"Extended Module: "),
    ("xz", b"\xfd7zXZ\0\0"),
    ("zip", b"PK00PK\x03\x04"),
];

const TEXT: &[(&str, &[u8])] = &[
    ("ers", b"DatasetHeader Begin"),
    ("smil", b"<smil>"),
    ("vbm", b"<BackupMeta Version="),
    ("svg", b"<svg xmlns=\"http://www.w3.org/2000/svg\""),
];

// fidentify.c passes a zero-filled block to its header callbacks. Keep
// padding local to label decisions, never the boundary readers or View.
pub(super) fn prefix<const N: usize>(v: &View<'_>) -> io::Result<[u8; N]> {
    let mut header = [0; N];
    v.read_at(0, &mut header[..v.len().min(N as u64) as usize])?;
    Ok(header)
}

pub(super) fn identify(
    v: &View<'_>,
    hints: &[String],
    fallback: bool,
) -> io::Result<Option<(&'static str, String)>> {
    let enabled = |hint: &str| hints.is_empty() || hints.iter().any(|h| h == hint);
    let b = &prefix::<68>(v)?;

    if let Some(&(key, _)) = PREFIXES
        .iter()
        .find(|(key, sig)| b.starts_with(sig) && enabled(key))
    {
        return Ok(Some((key, key.into())));
    }
    if enabled("tx?") {
        if let Some(&(ext, _)) = TEXT.iter().find(|(_, sig)| b.starts_with(sig)) {
            return Ok(Some(("fasttxt", ext.into())));
        }
        if b.starts_with(b"BEGIN:VCALENDAR") && b[15] != 0 {
            return Ok(Some(("fasttxt", "ics".into())));
        }
        let bom = b.starts_with(b"\xef\xbb\xbf<?xml version=");
        if bom || b.starts_with(b"<?xml version=") {
            let data = window(v)?;
            return Ok(Some(("fasttxt", xml(&data, bom).into())));
        }
    }

    if let Some((key, extension)) = common::identify(v, b, enabled)? {
        return Ok(Some((key, extension.into())));
    }
    if fallback && let Some((key, extension)) = media::identify(v, b, enabled)? {
        return Ok(Some((key, extension.into())));
    }
    let pair = if fallback
        && enabled("torrent")
        && b.starts_with(b"d8:announce")
        && b[11].is_ascii_digit()
    {
        ("torrent", "torrent".into())
    } else if fallback
        && enabled("mid")
        && b.starts_with(b"MThd\0\0\0\x06")
        && u16::from_be_bytes([b[8], b[9]]) <= 2
        && b[10..12] != [0; 2]
    {
        ("mid", "mid".into())
    } else if fallback
        && enabled("flac")
        && b.starts_with(b"fLaC")
        && matches!(b[4], 0 | 128)
        && v.len() < 8
    {
        ("flac", "flac".into())
    } else if fallback && enabled("ogg") && b.starts_with(b"OggS") && v.len() == 4 {
        ("ogg", "ogg".into())
    } else if fallback
        && enabled("gz")
        && b.starts_with(b"\x1f\x8b\x08")
        && let Some((ext, _)) = partial::gzip(v)?
    {
        ("gz", ext.into())
    } else if fallback
        && enabled("tar")
        // legacy::identify handles complete TAR registrations. EOF
        // can supply the terminating NUL for either magic at byte 257.
        && (262..265).contains(&v.len())
        && let h = prefix::<265>(v)?
        && (&h[257..263] == b"ustar\0" || &h[257..] == b"ustar  \0")
        && (h[154] == 0 || h[155] == b' ')
    {
        ("tar", "tar".into())
    } else if fallback
        && enabled("pnm")
        && let Some(ext) = pnm(b)
    {
        ("pnm", ext.into())
    } else if fallback
        && enabled("fits")
        && b.starts_with(b"SIMPLE  =")
        && fits(&window(v)?).is_some()
    {
        ("fits", "fits".into())
    } else if enabled("caf")
        && b.starts_with(b"caff\0\x01\0\0desc")
        && let Some(&size) = b[12..].first_chunk::<8>()
        && u64::from_be_bytes(size) < (1 << 41) - 1
    {
        ("caf", "caf".into())
    } else if enabled("e01")
        && b.starts_with(b"EVF\t\r\n\xff\0\x01")
        && let Some(&segment) = b[9..].first_chunk::<2>()
    {
        let id = u16::from_le_bytes(segment);
        let ext = if id <= 2199 {
            let letter = char::from(b'E' + (id / 100) as u8);
            format!("{letter}{:02}", id % 100)
        } else {
            format!("E01_{id:05}")
        };
        ("e01", ext)
    } else if enabled("fcs") && b.starts_with(b"FCS3.0") && fcs(&window(v)?) {
        ("fcs", "fcs".into())
    } else if enabled("ps") && b.starts_with(b"%!PS-Adobe-") {
        // EPSF- must start before byte 20, on the first line.
        let eps = (11..20)
            .take_while(|&i| b.get(i).is_some_and(|&c| c != b'\n'))
            .any(|i| b[i..].starts_with(b"EPSF-"));
        ("ps", if eps { "eps" } else { "ps" }.into())
    } else if fallback && enabled("xsv") && b.get(20..29) == Some(b"BLOCKL\xdc\x1dd") {
        ("xsv", "xsv".into())
    } else if fallback && enabled("mobi") && b.get(60..68) == Some(b"BOOKMOBI") {
        ("mobi", "mobi".into())
    } else {
        return Ok(None);
    };
    Ok(Some(pair))
}

// fidentify.c only runs file or data checks if the winning callback
// installed them. The Rust readers can also recognize other variants or
// return a generic text estimate after an earlier check failed.
pub(super) fn checked(
    v: &View<'_>,
    hints: &[String],
    file_size: u64,
    label: Option<FileLabel>,
) -> io::Result<Option<FileLabel>> {
    if let Some(hit) = &label
        && partial::incomplete_frame(v, hit)?
    {
        return Ok(None);
    }
    if let Some(hit) = &label
        && !matches!(hit.family.as_str(), "txt" | "dpx" | "zip")
    {
        return Ok(label);
    }
    let Some((family, extension)) = identify(v, hints, true)? else {
        return Ok(label);
    };
    match (family, extension.as_str()) {
        // No file or data check. A header suffices even with --check.
        ("bz2" | "pcx" | "torrent" | "tar", _) | ("mp4", "jp2") => (),
        // data_check_txt requires ten accepted bytes, already supplied
        // by the iCalendar registration itself.
        ("fasttxt", "ics") => (),
        // file_check_xz looks for the two footer bytes. This bounded
        // fallback does not validate the XZ index or any checksum.
        ("xz", _) if v.len() >= 9 && memchr::memmem::find(&window(v)?[7..], b"YZ").is_some() => (),
        // file_sql.c installs a size check only for a nonzero, current
        // page count. A stale count gives no evidence of an end.
        ("sqlite", _) => {
            let b = prefix::<96>(v)?;
            if b[28..32] != [0; 4] && b[24..28] == b[92..96] {
                return Ok(None);
            }
        }
        // A zero primary array or unknown EBML segment length disables
        // upstream's file_check_size even on very short inputs.
        ("fits", _) if fits(&window(v)?) == Some(0) => (),
        ("mkv", _) if media::unsized_segment(v)? => (),
        ("flac", _) => {
            let b = prefix::<8>(v)?;
            if b[5..8] != [0; 3] {
                return Ok(None);
            }
        }
        ("mp4", _) if partial::atoms(v)? => (),
        ("caf", _) if partial::caf(v)? => (),
        ("gz", _) if partial::gzip(v)?.is_some_and(|(_, checked)| checked) => (),
        ("riff", "avi") if partial::avi(v)? => (),
        ("fasttxt", "svg") => {
            if memchr::memmem::find(&window(v)?, b"</svg>").is_none() {
                return Ok(None);
            }
        }
        // UTFsize in utfsize.c stops at these bytes. data_check_txt
        // needs ten accepted bytes, and imposes no closing brace check.
        ("fasttxt", "rtf") => {
            let mut prefix = [0; 10];
            v.read_at(0, &mut prefix)?;
            if prefix.iter().any(
                |c| matches!(c, 0..=7 | 11 | 12 | 16..=31 | 127 | 0xc0 | 0xc1 | 0xf7 | 0xfd..=0xff),
            ) {
                return Ok(None);
            }
        }
        // file_check_xml searches for '>', even when it belongs only
        // to the declaration. Do not infer a well-formed document.
        ("fasttxt", "xml") => {
            if !window(v)?.contains(&b'>') {
                return Ok(None);
            }
        }
        // file_dpx.c reads the size big endian even for XPDS. An
        // unsatisfied size cannot fall through to a different reader.
        ("dpx", _) => {
            let b = prefix::<20>(v)?;
            let declared = u64::from(u32::from_be_bytes(b[16..].try_into().unwrap()));
            if declared > v.len() {
                return Ok(None);
            }
            if label
                .as_ref()
                .is_some_and(|l| l.size == Some(declared) && l.family == family)
            {
                return Ok(label);
            }
        }
        // file_check_zip validates the archive but fidentify does not
        // run the later renaming step. A verified JAR is still a ZIP.
        ("zip", "zip") => {
            return Ok(label
                .filter(|hit| hit.family == family)
                .map(|hit| FileLabel { extension, ..hit }));
        }
        // A failed PDF trailer check cannot restart as generic text.
        ("pdf", _) => return Ok(None),
        _ => return Ok(label),
    }
    Ok(Some(FileLabel::header(family, extension, file_size)))
}

fn window(v: &View<'_>) -> io::Result<Vec<u8>> {
    let mut data = vec![0; v.len().min(65536) as usize];
    v.read_at(0, &mut data)?;
    Ok(data)
}

// file_txt.c scans for the first matching tag up to NUL, including nested
// tags. Its BOM variant checks just the first eight bytes of "<Archive ...".
fn xml(data: &[u8], bom: bool) -> &'static str {
    const TAGS: &[(&[u8], &str)] = &[
        (b"<Grisbi>", "gsb"),
        (b"<collection type=\"GC", "gcs"),
        (b"<html", "html"),
        (b"<Version>QBFSD", "fst"),
        (b"<svg", "svg"),
        (b"<!DOCTYPE CDXML", "cdxml"),
        (b"<!DOCTYPE plist ", "plist"),
        (b"<gpx ", "gpx"),
        (b"<PremiereData Version=", "prproj"),
        (b"<SCRIBUS", "sla"),
        (b"<FictionBook", "fb2"),
        (b"<office:document", "fods"),
    ];
    let tags = if bom {
        &[(b"<Archive".as_slice(), "ghx")][..]
    } else {
        TAGS
    };
    let text = &data[..memchr::memchr(0, data).unwrap_or(data.len())];
    for i in memchr::memchr_iter(b'<', text) {
        for &(tag, ext) in tags {
            if text[i..]
                .get(..tag.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(tag))
            {
                return ext;
            }
        }
    }
    "xml"
}

// In file_fcs.c malformed fixed-width fields read as zero. Delimited TEXT
// offsets stop at the delimiter, a trailing space or the C overflow guard.
fn number(field: &[u8], delimiter: Option<u8>) -> u64 {
    let mut n = 0u64;
    for &byte in field {
        if byte.is_ascii_digit() {
            n = n * 10 + u64::from(byte - b'0');
            if n > 0x1999_9999_9999_9998 {
                return n;
            }
        } else if Some(byte) == delimiter || (delimiter.is_some() && n > 0 && byte == b' ') {
            return n;
        } else if byte != b' ' || n != 0 {
            return 0;
        }
    }
    n
}

fn fcs(data: &[u8]) -> bool {
    let Some(header) = data.first_chunk::<58>() else {
        return false;
    };
    let [
        start,
        end,
        data_start,
        data_end,
        analysis_start,
        analysis_end,
    ] = [10, 18, 26, 34, 42, 50].map(|i| number(&header[i..i + 8], None));
    if start > end || data_start > data_end || analysis_start > analysis_end {
        return false;
    }
    let mut ends = [data_end, analysis_end, 0];
    if (data_end == 0 || analysis_end == 0)
        && let Some(&delimiter) = data.get(start as usize)
    {
        // The C callback searches from byte zero up to, but excluding, text_end.
        let text = &data[..data.len().min(end as usize)];
        for i in memchr::memchr_iter(delimiter, text) {
            for (index, key) in [b"$ENDDATA".as_slice(), b"$ENDANALYSIS", b"$ENDSTEXT"]
                .iter()
                .enumerate()
            {
                if let Some(value) = text[i + 1..].strip_prefix(*key)
                    && value.len() > 1
                    && value[0] == delimiter
                {
                    ends[index] = number(&value[1..], Some(delimiter));
                }
            }
        }
    }
    ends.iter().all(|&n| n < (1 << 63) - 9)
}

// Restrict successful boundary matches as well as plain header labels.
pub(super) fn registered(v: &View<'_>, family: &str) -> io::Result<bool> {
    match family {
        "pnm" => {
            let mut b = [0; 8];
            if v.len() < 8 {
                return Ok(false);
            }
            v.read_at(0, &mut b)?;
            Ok(pnm(&b).is_some())
        }
        "fits" => Ok(fits(&window(v)?).is_some()),
        "dpx" => {
            let mut b = [0; 20];
            v.read_at(0, &mut b)?;
            Ok(media::dpx(&b))
        }
        _ => Ok(true),
    }
}

fn pnm(b: &[u8]) -> Option<&'static str> {
    let h = b.first_chunk::<8>()?;
    if h[0] != b'P' || &h[2..5] != b"\n# " || !h[5..].iter().all(|c| (32..=126).contains(c)) {
        return None;
    }
    match h[1] {
        b'1' | b'4' => Some("pbm"),
        b'2' | b'5' => Some("pgm"),
        b'3' | b'6' => Some("ppm"),
        _ => None,
    }
}

// file_fits.c checks the unpadded primary array size. It accepts zero
// and rejects a nonempty array smaller than one 2880-byte FITS block.
fn fits(data: &[u8]) -> Option<u64> {
    const MAX: u64 = (1 << 41) - 1;
    let mut size = 1u64;
    // Include a partial card. Missing digits read as zero, just as in
    // the padded C buffer. A partial "NAXIS" can disable the size check.
    for card in data.chunks(80).take_while(|c| !c.starts_with(b"END ")) {
        if size > MAX {
            size = 0;
        }
        if !card.starts_with(b"BITPIX") && !card.starts_with(b"NAXIS") {
            continue;
        }
        let mut n = 0u64;
        if let Some(eq) = memchr::memchr(b'=', card) {
            let mut chars = card[eq + 1..]
                .iter()
                .copied()
                .skip_while(|&c| c == b' ')
                .peekable();
            chars.next_if_eq(&b'-');
            for c in chars.take_while(u8::is_ascii_digit) {
                n = n * 10 + u64::from(c - b'0');
                if n >= MAX {
                    break;
                }
            }
        }
        if card.starts_with(b"NAXIS ") {
            if n == 0 {
                size = 0;
            }
        } else if n > MAX {
            size = 0;
        } else if card.starts_with(b"BITPIX") {
            if n > 0 {
                size = size.wrapping_mul(n.div_ceil(8));
            }
        } else {
            size = size.wrapping_mul(n);
        }
    }
    (size == 0 || (2880..=MAX).contains(&size)).then_some(size)
}
