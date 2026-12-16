//! Block checks ported from file_mov.c, file_flv.c and file_mkv.c
//! (GPL-2.0-or-later, see NOTICE).
use super::{Check, Reader, View, be32};
use std::io;

fn atom_size(h: &[u8]) -> Option<u64> {
    match be32(h) {
        1 => {
            let n = u64::from_be_bytes(h.get(8..16)?.try_into().unwrap());
            (16..1 << 47).contains(&n).then_some(n)
        }
        n if n >= 8 => Some(u64::from(n)),
        _ => None,
    }
}

pub(super) fn mov_header(h: &[u8]) -> Option<(&'static str, Check)> {
    let mut pos = 0;
    while pos + 16 <= h.len() {
        let atom = &h[pos..];
        let n = atom_size(atom)?;
        let end = pos as u64 + n;
        let ext = match &atom[4..8] {
            b"pnot" if n != 20 => return None,
            b"wide" if n != 8 => return None,
            b"moov" if n > 1 << 24 => return None,
            b"pnot" | b"wide" | b"moov" => Some("mov"),
            b"mdat" if atom.starts_with(b"der.mdat\" anim=\"") => return None,
            b"mdat" => Some("mov"),
            b"ftyp" if !(20..=256).contains(&n) || n % 4 != 0 => return None,
            b"ftyp" => match &atom[8..12] {
                b"isom" | b"mp41" | b"mp42" | b"mmp4" | b"XAVC" | [b'M', b'4', b'B' | b'P', _] => {
                    Some("mp4")
                }
                b"M4A " => Some("m4a"),
                [b'3', b'g', b'p', _] => Some("3gp"),
                [b'3', b'g', b'2', _] => Some("3g2"),
                b"heic" => Some("heic"),
                b"crx " => Some("cr3"),
                b"qt  " => Some("mov"),
                b"jp2 " => return (end <= h.len() as u64).then_some(("jp2", Check::UntilNext)),
                _ => None,
            },
            _ => None,
        };
        if let Some(ext) = ext {
            return Some((ext, Check::Mov(end)));
        }
        if end > h.len() as u64 {
            return None;
        }
        pos = end as usize;
    }
    None
}

// Keep the first block in which a complete, unrecognized atom header
// becomes available. A 64-bit length may require a second block.
fn walk(r: &mut Reader<'_>, next: &mut u64) -> io::Result<Option<u64>> {
    let len = r.len as u64;
    while *next + 8 <= len {
        let pos = *next;
        let h = r.bytes(pos as usize, (len - pos).min(16) as usize)?;
        let width = if be32(h) == 1 { 16 } else { 8 };
        if pos + width > len {
            break;
        }
        if !matches!(
            &h[4..8],
            b"cmov"
                | b"cmvd"
                | b"dcom"
                | b"frea"
                | b"free"
                | b"ftyp"
                | b"jp2h"
                | b"mdat"
                | b"mdia"
                | b"meta"
                | b"moov"
                | b"PICT"
                | b"pnot"
                | b"skip"
                | b"stbl"
                | b"thum"
                | b"trak"
                | b"uuid"
                | b"wide"
        ) {
            return Ok(Some(pos + width));
        }
        let Some(n) = atom_size(h) else {
            return Ok(Some(pos + width));
        };
        *next += n;
    }
    Ok(None)
}

pub(crate) fn mov_continuation(prefix: &View<'_>, next: &mut u64) -> io::Result<bool> {
    let mut r = Reader::new(prefix);
    if *next == 0 {
        let h = r.bytes(0, r.len.min(super::CHUNK))?;
        let Some((_, Check::Mov(start))) = mov_header(h) else {
            return Ok(false);
        };
        *next = start;
    }
    Ok(walk(&mut r, next)?.is_none() && *next == prefix.len())
}

pub(super) fn mov_end(r: &mut Reader<'_>, mut pos: u64) -> io::Result<u64> {
    Ok(walk(r, &mut pos)?.unwrap_or(r.len as u64))
}

pub(super) fn flv(r: &mut Reader<'_>, offset: u32, block: u32) -> io::Result<u64> {
    let mut pos = u64::from(offset);
    let mut last = 0;
    while pos + 15 < r.len as u64 {
        let h = r.bytes(pos as usize, 15)?;
        let prev = be32(h);
        if prev != 11 + last && !(prev == 0 && pos < u64::from(block)) {
            return Ok(0);
        }
        last = be32(&h[4..]) & 0xff_ffff;
        if h[4] & 0xc0 != 0 || last == 0 || h[12..15] != [0; 3] {
            return Ok(pos + 16);
        }
        pos += 15 + u64::from(last);
    }
    Ok(r.len as u64)
}

// Read one EBML variable-width integer, consuming its marker bit.
fn vint(buf: &mut &[u8]) -> Option<(usize, u64)> {
    let width = buf.first()?.leading_zeros() as usize + 1;
    if width > 8 {
        return None;
    }
    let (bytes, rest) = buf.split_at_checked(width)?;
    *buf = rest;
    let value = bytes.iter().fold(0u64, |v, &b| (v << 8) | u64::from(b));
    Some((width, value ^ (1 << (width * 7))))
}

fn element<'a>(buf: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (_, n) = vint(buf)?;
    let (data, rest) = buf.split_at_checked(usize::try_from(n).ok()?)?;
    *buf = rest;
    Some(data)
}

pub(super) fn mkv(h: &[u8]) -> Option<(&'static str, Check)> {
    let mut rest = h.get(4..)?;
    let mut header = element(&mut rest)?;
    rest = rest.strip_prefix(b"\x18\x53\x80\x67")?;
    let (width, size) = vint(&mut rest)?;
    let check = if size == 0 || size == (1 << (width * 7)) - 1 {
        Check::UntilNext
    } else {
        Check::Size((h.len() - rest.len()) as u64 + size)
    };
    loop {
        let id = vint(&mut header)?;
        let value = element(&mut header)?;
        if id == (2, 0x0282) {
            let extension = match value {
                b"matroska" | b"matroska\0" => "mkv",
                b"webm" | b"webm\0" => "webm",
                _ => "ebml",
            };
            return Some((extension, check));
        }
    }
}
