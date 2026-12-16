//! Block carving for PhotoRec's paranoid_no mode. PhotoRec skips file_check
//! but keeps header checks, streaming errors, minimum sizes and complete blocks.
//! Ported from photorec.c, psearchn.c and file_{7z,bmp,che,fbx,fds,gif,jpg,
//! nes,ogg,pdf,png,riff,sql,zip}.c (GPL-2.0-or-later, see NOTICE).
use super::{BLOCK, CHUNK, Reader};
use crate::{Extent, Integrity, Signature, View};
use std::io;

mod additional;
mod records;
mod registered;
mod streams;
mod video;

type Probe = io::Result<Option<Extent>>;

#[derive(Clone, Copy)]
pub(crate) struct Grid {
    pub block: u32,
    // psearchn.c clears the lookbehind after a successful recovery, even
    // when this candidate's first block ended the preceding file.
    pub reset_previous: bool,
}

pub(crate) fn handles(sig: &Signature) -> bool {
    discovery_handles(sig, true)
}

// Keep the original discovery filters for scans with final validation.
pub(crate) fn discovery_handles(sig: &Signature, blocks: bool) -> bool {
    if blocks && sig.structured && (additional::handles(sig) || registered::handles(sig)) {
        return true;
    }
    sig.structured
        && sig.offset == 0
        && matches!(
            sig.key.as_str(),
            "7z" | "bmp"
                | "che"
                | "fbx"
                | "fds"
                | "gif"
                | "jpg"
                | "nes"
                | "ogg"
                | "pdf"
                | "png"
                | "riff"
                | "sqlite"
                | "zip"
        )
}

fn le16(b: &[u8]) -> u16 {
    u16::from_le_bytes(b[..2].try_into().unwrap())
}
fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes(b[..4].try_into().unwrap())
}
fn be16(b: &[u8]) -> u16 {
    u16::from_be_bytes(b[..2].try_into().unwrap())
}
fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes(b[..4].try_into().unwrap())
}

enum Check {
    Size(u64),
    UntilNext,
    Png(bool),
    Jpeg(usize),
    Gif(usize),
    Ogg,
    Avi(u64),
    Mov(u64),
    Flv(u32),
    Midi,
    Flac,
    Photoshop(bool),
    Marker(&'static [u8]),
    Amr,
    Caf,
    WavPack,
    Records(records::Layout, u64),
}
pub(crate) use video::mov_continuation;

// All reads are bounded by both the current free run and the estimate cap.
// Defer data checks until the scanner supplies the next accepted start.
pub(crate) fn probe(sig: &Signature, v: &View<'_>, grid: Option<Grid>) -> Probe {
    use Check::*;
    // These permissive readers already implement the same header and
    // minimum length tests, with no streaming or final file checks.
    if matches!(
        sig.key.as_str(),
        "tar" | "exr" | "lz" | "lzo" | "pcap" | "plist"
    ) {
        return super::probe(sig, v);
    }
    let mut r = Reader::new(v);
    let len = r.len;
    let window = match sig.key.as_str() {
        "mp4" | "tif" | "doc" | "mkv" | "ape" | "asf" | "lnk" => CHUNK,
        "myo" => 2516,
        _ => BLOCK,
    };
    // The ISO registration and its fields are relative to sector 16.
    let base = if sig.key == "iso" { 32768 } else { 0 };
    if base > len || base > sig.offset {
        return Ok(None);
    }
    let h = r.bytes(base, (len - base).min(window))?;
    if !h
        .get(sig.offset - base..)
        .is_some_and(|p| p.starts_with(&sig.magic))
    {
        return Ok(None);
    }
    let (extension, check) = match sig.key.as_str() {
        "7z" if h.len() >= 32 && h[6] == 0 => {
            let offset = u64::from_le_bytes(h[12..20].try_into().unwrap());
            let size = u64::from_le_bytes(h[20..28].try_into().unwrap());
            if offset > 0x7000_0000_0000_0000 || !(1..=0x7000_0000_0000_0000).contains(&size) {
                return Ok(None);
            }
            ("7z", Size(32 + offset + size))
        }
        "bmp" if len >= 65 => {
            let size = le32(&h[2..]);
            let dib = le32(&h[14..]);
            if size < 65
                || h[6..10] != [0; 4]
                || le32(&h[10..]) >= size
                || dib >= size
                || !matches!(dib, 12 | 40 | 52 | 56 | 64 | 108 | 124)
            {
                return Ok(None);
            }
            ("bmp", Size(u64::from(size)))
        }
        "che" if len >= 25 => ("che", UntilNext),
        "fbx" => ("fbx", UntilNext),
        "fds" if len >= 16 => ("fds", Size(16 + u64::from(h[4]) * 65500)),
        "nes" if len >= 16 => (
            "nes",
            Size(16 + u64::from(h[4]) * 16384 + u64::from(h[5]) * 8192),
        ),
        "gif" if len >= 42 => {
            let pos = 13 + palette(h[10]);
            if pos >= len || !matches!(r.bytes(pos, 1)?[0], 0x21 | 0x2c) {
                return Ok(None);
            }
            ("gif", Gif(pos))
        }
        "jpg" => {
            let Some(start) = jpeg_scan(&mut r)? else {
                return Ok(None);
            };
            ("jpg", Jpeg(start))
        }
        "ogg" if len >= 27 => {
            if h.get(28..35) == Some(b"\x80theora") || h.get(120..127) == Some(b"\x80theora") {
                ("ogv", Ogg)
            } else {
                ("ogg", Ogg)
            }
        }
        "pdf" if h.starts_with(b"%PDF-1") && h.get(6).is_some_and(|c| (32..=126).contains(c)) => {
            let Some(size) = pdf_length(h) else {
                return Ok(None);
            };
            if memchr::memmem::find(h, b"<</Illustrator ").is_some() {
                ("ai", Size(size))
            } else {
                ("pdf", Size(size))
            }
        }
        "png" if len >= 16 && h[12..16].iter().all(u8::is_ascii_alphabetic) => match h[0] {
            0x8a => ("mng", Png(true)),
            0x8b => ("jng", Png(false)),
            0x89 if &h[12..16] != b"IHDR"
                || (len >= 29
                    && be32(&h[16..]) != 0
                    && be32(&h[20..]) != 0
                    && matches!(
                        (h[25], h[24]),
                        (0, 1 | 2 | 4 | 8 | 16) | (2 | 4 | 6, 8 | 16) | (3, 1 | 2 | 4 | 8)
                    )) =>
            {
                ("png", Png(false))
            }
            _ => return Ok(None),
        },
        "riff" if len >= 12 => {
            let Some((ext, size)) = riff(h) else {
                return Ok(None);
            };
            (
                ext,
                if &h[8..12] == b"AVI " {
                    Avi(size)
                } else {
                    Size(size)
                },
            )
        }
        "sqlite" if len >= 100 => {
            let page = u16::from_be_bytes([h[16], h[17]]);
            if page != 1 && (page < 512 || !page.is_power_of_two()) {
                return Ok(None);
            }
            if h[24..28] == h[92..96] && be32(&h[28..]) != 0 {
                let n = if page == 1 { 65536 } else { u64::from(page) };
                ("sqlite", Size(n * u64::from(be32(&h[28..]))))
            } else {
                ("sqlite", UntilNext)
            }
        }
        "zip" if h.starts_with(b"PK00PK\x03\x04") => ("zip", UntilNext),
        "zip" if len >= 30 && le16(&h[4..]) >= 10 && (1..=4096).contains(&le16(&h[26..])) => {
            let ext = match h.get(30..30 + le16(&h[26..]) as usize) {
                Some(b"Song.xml") => "xrns",
                Some(b"Home") => "sh3d",
                Some(b"project.json") => "sb3",
                Some(b"Index/Document.iwa") => "numbers",
                Some(b"[Content_Types].xml") => {
                    if memchr::memmem::find(h, b"xl/").is_some() {
                        "xlsx"
                    } else if memchr::memmem::find(h, b"ppt/").is_some() {
                        "pptx"
                    } else if memchr::memmem::find(h, b"visio/").is_some() {
                        "vsdx"
                    } else {
                        "docx"
                    }
                }
                _ => "zip",
            };
            (ext, UntilNext)
        }
        key => match additional::header(key, h).or_else(|| registered::header(sig, h, len)) {
            Some(result) => result,
            None => return Ok(None),
        },
    };
    let extension = if extension == "e01" {
        registered::segment(le16(r.bytes(9, 2)?))
    } else {
        extension.into()
    };
    let mut size = len as u64;
    if let Some(grid) = grid {
        let block = grid.block;
        let stop = match check {
            Size(n) => n,
            UntilNext => size,
            Png(mng) => png(&mut r, mng)? as u64,
            Jpeg(pos) => jpeg(&mut r, pos)? as u64,
            Gif(pos) => gif(&mut r, pos)? as u64,
            Ogg => ogg(&mut r)? as u64,
            Avi(pos) => avi(&mut r, pos)?,
            Mov(pos) => video::mov_end(&mut r, pos)?,
            Flv(pos) => video::flv(&mut r, pos, block)?,
            Midi => additional::midi(&mut r)?,
            Flac => r.flac()? as u64,
            Photoshop(large) => additional::photoshop(&mut r, large)?,
            Marker(bytes) => streams::marker(&mut r, bytes, grid)?,
            Amr => streams::amr(&mut r, grid)?,
            Caf => streams::caf(&mut r, grid)?,
            WavPack => streams::wavpack(&mut r, grid)?,
            Records(layout, pos) => layout.scan(&mut r, pos, grid)?,
        };
        // Only a DC_ERROR discards the written blocks. Keep the last block
        // on DC_STOP, without padding beyond the selected bytes.
        if stop == 0 {
            return Ok(None);
        }
        size = stop.min(size).next_multiple_of(u64::from(block)).min(size);
    }
    Ok(Some(Extent {
        size,
        extension,
        integrity: Integrity::Estimated,
    }))
}

// Only linearized PDF files with an explicit /L carry a data_check_size.
// Ordinary PDFs have no streaming end marker in PhotoRec.
fn pdf_length(h: &[u8]) -> Option<u64> {
    let Some(at) = memchr::memmem::find(h, b"Linearized") else {
        return Some(u64::MAX);
    };
    let dict = h[at + 10..].split(|&b| b == b'>').next()?;
    let Some(at) = memchr::memmem::find(dict, b"/L") else {
        return Some(u64::MAX);
    };
    let mut n = 0u64;
    for &b in dict[at + 2..]
        .trim_ascii_start()
        .iter()
        .take_while(|c| c.is_ascii_digit())
    {
        n = n * 10 + u64::from(b - b'0');
        if n >= 1 << 41 {
            return None;
        }
    }
    Some(if n == 0 { u64::MAX } else { n })
}

fn riff(h: &[u8]) -> Option<(&'static str, u64)> {
    let kind = &h[8..12];
    if h.starts_with(b"RIFX") {
        return (kind == b"Egg!").then_some(("aep", u64::MAX));
    }
    if !kind[..3].iter().all(u8::is_ascii_uppercase)
        || !matches!(kind[3], b'A'..=b'Z'| b'0'..=b'9' | b' ')
    {
        return None;
    }
    let size = u64::from(le32(&h[4..]));
    let ext = match kind {
        b"NUND" => return Some(("cpr", u64::from(be32(&h[4..])) + 12)),
        b"ACON" => return (size >= 12).then_some(("ani", size)),
        b"CDDA" => "cda",
        [b'C', b'D', b'R', _] => "cdr",
        b"RMP3" | b"WAVE" => "wav",
        b"RMID" => "mid",
        b"IDF " if h.get(12..16) == Some(b"LIST") => "idf",
        b"AGNX" => "agn",
        b"MDLX" => "mdl",
        b"QLCM" => "qcp",
        b"WEBP" => "webp",
        _ => "avi",
    };
    (size >= 4 || kind == b"AVI ").then_some((ext, size + 8))
}

fn avi(r: &mut Reader<'_>, mut pos: u64) -> io::Result<u64> {
    // A truncated "LIST movi" followed by raw video chunks selects
    // data_check_avi_stream instead of the normal AVIX continuation.
    if (12..=CHUNK as u64 - 4).contains(&pos) && pos + 4 <= r.len as u64 {
        let start = r.bytes(pos as usize - 12, 16)?;
        if start.starts_with(b"LIST\x04\0\0\0movi") && &start[14..] == b"db" {
            while pos + 8 <= r.len as u64 {
                let chunk = r.bytes(pos as usize, 8)?;
                if &chunk[2..4] != b"db" {
                    return Ok(pos + 8);
                }
                pos += 8 + u64::from(le32(&chunk[4..]));
            }
            return Ok(r.len as u64);
        }
    }
    while pos + 12 <= r.len as u64 {
        let h = r.bytes(pos as usize, 12)?;
        if !h.starts_with(b"RIFF") || &h[8..12] != b"AVIX" {
            return Ok(pos + 12);
        }
        pos += 8 + u64::from(le32(&h[4..]));
    }
    Ok(r.len as u64)
}

fn png(r: &mut Reader<'_>, mng: bool) -> io::Result<usize> {
    let end = if mng { b"MEND" } else { b"IEND" };
    let mut pos = 8;
    while pos + 8 <= r.len {
        let h = r.bytes(pos, 8)?;
        if &h[4..] == end {
            return Ok(pos + 8);
        }
        if !h[4..].iter().all(u8::is_ascii_alphabetic) {
            return Ok(0);
        }
        let next = pos as u64 + 12 + u64::from(be32(h));
        pos = next.min(r.len as u64) as usize;
    }
    Ok(r.len)
}

fn palette(flags: u8) -> usize {
    if flags & 0x80 == 0 {
        0
    } else {
        6 << (flags & 7)
    }
}

fn gif(r: &mut Reader<'_>, mut pos: usize) -> io::Result<usize> {
    while pos + 1 < r.len {
        let tag = r.bytes(pos, 1)?[0];
        match tag {
            0x21 => pos += 2,
            0x2c if pos + 20 >= r.len => break,
            0x2c => pos += 11 + palette(r.bytes(pos + 9, 1)?[0]),
            0x3b => return Ok(pos + 2),
            _ => return Ok(0),
        }
        while pos + 1 < r.len {
            let size = r.bytes(pos, 1)?[0] as usize;
            pos += 1 + size;
            if size == 0 {
                break;
            }
        }
    }
    Ok(r.len)
}

fn ogg(r: &mut Reader<'_>) -> io::Result<usize> {
    let mut pos = 0;
    // data_check_ogg needs 27 + 255 bytes of lookahead plus one byte.
    while pos + 282 < r.len {
        let h = r.bytes(pos, 282)?;
        if !h.starts_with(b"OggS\0") {
            return Ok(pos + 283);
        }
        let table = &h[27..27 + h[26] as usize];
        pos += 27 + table.len() + table.iter().map(|&n| n as usize).sum::<usize>();
    }
    Ok(r.len)
}

// Walk metadata through the first start-of-scan marker. Reject malformed
// Huffman tables here even when the final decoder is disabled.
fn jpeg_scan(r: &mut Reader<'_>) -> io::Result<Option<usize>> {
    let mut pos = 2;
    while pos + 4 <= r.len {
        let h = r.bytes(pos, 4)?;
        if h[0] != 0xff {
            return Ok(None);
        }
        let size = usize::from(u16::from_be_bytes([h[2], h[3]]));
        let next = pos + 2 + size;
        match h[1] {
            0xff => {
                pos += 1;
                continue;
            }
            0xda => return Ok(Some(next)),
            0xc4 => {
                let mut i = pos + 4;
                if size + 2 < 18 || next > r.len {
                    return Ok(None);
                }
                while i < next {
                    if i + 17 > next {
                        return Ok(None);
                    }
                    let table = r.bytes(i, 17)?;
                    let symbols = table[1..].iter().map(|&n| n as usize).sum::<usize>();
                    if table[0] & !0x13 != 0 || symbols > 255 {
                        return Ok(None);
                    }
                    i += 17 + symbols;
                }
                if i != next {
                    return Ok(None);
                }
            }
            0xc0 => {
                if size < 8 || next > r.len {
                    return Ok(None);
                }
                let f = r.bytes(pos + 4, 6)?;
                if f[0] != 8 || f[3..5] == [0, 0] || f[5] == 0 || size < 8 + 3 * usize::from(f[5]) {
                    return Ok(None);
                }
            }
            0xc1..=0xcf | 0xdb | 0xdd | 0xe0..=0xef | 0xfe => (),
            _ => return Ok(None),
        }
        pos = next;
    }
    Ok(None)
}

fn jpeg(r: &mut Reader<'_>, mut pos: usize) -> io::Result<usize> {
    while pos + 1 < r.len {
        let n = (r.len - pos).min(CHUNK);
        let b = r.bytes(pos, n)?;
        for i in memchr::memchr_iter(0xff, &b[..n - 1]) {
            match b[i + 1] {
                0 | 0xd0..=0xd7 => (),
                // A progressive scan disables further streaming checks.
                0xda | 0xc4 => return Ok(r.len),
                // EOI or an unexpected marker stops in the current block.
                _ => return Ok(pos + i + 2),
            }
        }
        pos += n - 1;
    }
    Ok(r.len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cancel, Options, catalog, compat::LIMIT};
    use std::{io::Write, sync::atomic::AtomicU64};

    const GRID: Option<Grid> = Some(Grid {
        block: 512,
        reset_previous: false,
    });

    fn signature(key: &str) -> Signature {
        catalog::signatures(&Options::default())
            .unwrap()
            .into_iter()
            .find(|s| s.key == key)
            .unwrap()
    }

    #[test]
    fn marker_across_reads_and_shared_probe_budget() -> io::Result<()> {
        let sig = signature("jpg");
        let header = b"\xff\xd8\xff\xda\0\x08\x01\x01\0\0?\0";
        let mut bytes = header.to_vec();
        // Leave the FF at the end of the first entropy read. Byte stuffing
        // and restart markers are legal within the scan.
        bytes.extend(b"\xff\0\xff\xd2");
        bytes.resize(header.len() + CHUNK - 1, 1);
        bytes.extend(b"\xff\xd9");
        let mut file = tempfile::tempfile()?;
        file.write_all(&bytes)?;
        file.set_len((CHUNK + 4096) as u64)?;
        let cancel = Cancel::default();
        let view = View::new(&file, 0, file.metadata()?.len(), &cancel)?;
        let budget = AtomicU64::new(BLOCK as u64);
        let limited = view.clone().with_probe_budget(&budget);
        assert!(probe(&sig, &limited, None)?.is_some());
        assert!(probe(&sig, &limited, GRID).is_err());
        let extent = probe(&sig, &view, GRID)?.unwrap();
        assert_eq!(extent.size, (CHUNK + 512) as u64);
        assert_eq!(extent.integrity, Integrity::Estimated);
        cancel.cancel();
        assert!(probe(&sig, &view, GRID).is_err());
        Ok(())
    }

    #[test]
    fn short_headers_and_oversized_lengths() -> io::Result<()> {
        let cancel = Cancel::default();
        for (key, bad) in [
            (
                "jpg",
                b"\xff\xd8\xff\xc4\0\x05\0\0\0\xff\xda\0\x08".as_slice(),
            ),
            ("pdf", b"%PDF-1.5 Linearized /L 2199023255552"),
            (
                "7z",
                b"7z\xbc\xaf\x27\x1c\0\0\0\0\0\0\xff\xff\xff\xff\xff\xff\xff\xff\x01",
            ),
            ("bmp", b"BM\x90\0\0\0\x01\0\0\0\x36\0\0\0\x28"),
            ("sqlite", b"SQLite format 3\0\x05"),
            ("zip", b"PK\x03\x04\x08"),
        ] {
            let sig = signature(key);
            let mut file = tempfile::tempfile()?;
            file.write_all(bad)?;
            file.set_len(512)?;
            let full = View::new(&file, 0, 512, &cancel)?;
            assert!(probe(&sig, &full, None)?.is_none(), "{key}");
            for len in 0..sig.magic.len() {
                let short = View::new(&file, 0, len as u64, &cancel)?;
                assert!(probe(&sig, &short, GRID)?.is_none(), "{key}");
            }
        }
        let mut file = tempfile::tempfile()?;
        file.write_all(b"%PDF-1.6")?;
        file.set_len(LIMIT + 512)?;
        let view = View::new(&file, 0, file.metadata()?.len(), &cancel)?;
        assert_eq!(probe(&signature("pdf"), &view, GRID)?.unwrap().size, LIMIT);
        Ok(())
    }
}
