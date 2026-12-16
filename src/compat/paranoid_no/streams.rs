//! Streaming and media callbacks from file_{amr,ape,asf,axp,caf,dpx,dxf,
//! icns,pcx,ps,raf,rm,wv}.c (GPL-2.0-or-later, see NOTICE).
use super::{CHUNK, Check, Grid, Reader, be32, le16, le32};
use std::io;

const MAX: u64 = (1 << 41) - 1;

fn be64(b: &[u8]) -> u64 {
    u64::from_be_bytes(b[..8].try_into().unwrap())
}

fn le64(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[..8].try_into().unwrap())
}

pub(super) fn header<'a>(key: &'a str, h: &[u8], len: usize) -> Option<(&'a str, Check)> {
    use Check::*;
    let check = match key {
        "amr" if h.starts_with(b"#!AMR\n") && h.len() >= 10 && amr_frame(&h[6..]).is_some() => Amr,
        "ape" if h.len() >= 28 => {
            let channels = if le16(&h[4..]) >= 3980 {
                let n = le32(&h[8..]) as usize;
                if n < 52 || (1..24).contains(&le32(&h[20..])) {
                    return None;
                }
                let header = h.get(n..)?;
                if header.len() <= 24 {
                    return None;
                }
                le16(&header[18..])
            } else {
                if le32(&h[12..]) == 0 || le32(&h[24..]) == 0 {
                    return None;
                }
                le16(&h[10..])
            };
            if !(1..=2).contains(&channels) {
                return None;
            }
            UntilNext
        }
        "asf" if h.len() >= 30 => return asf(h, len),
        "caf" if h.len() >= 20 && &h[8..12] == b"desc" && be64(&h[12..]) < MAX => Caf,
        // Both DPX registrations read a big-endian size in file_dpx.c.
        "dpx" if h.len() >= 20 && &h[8..16] == b"V1.0\0\0\0\0" && be32(&h[16..]) >= 768 => {
            Size(u64::from(be32(&h[16..])).min(10 << 20))
        }
        "icns" if h.len() >= 16 && icon(&h[8..12]) => {
            let size = be32(&h[4..]);
            let first = be32(&h[12..]);
            if size < 16 || !(8..=size - 8).contains(&first) {
                return None;
            }
            Size(u64::from(size))
        }
        // The packed C struct has only one DPI field. Its Reserved and
        // BytesPerLine are at bytes 62 and 64, unlike a full PCX header.
        "pcx"
            if h.len() >= 128
                && matches!(h[1], 0 | 2..=5)
                && h[2] <= 1
                && matches!(h[3], 1 | 4 | 8 | 24)
                && h[62] == 0
                && le16(&h[4..]) <= le16(&h[8..])
                && le16(&h[6..]) <= le16(&h[10..])
                && le16(&h[64..]) != 0
                && h[64] & 1 == 0
                && h[72..74] == [0; 2]
                && h[126..128] == [0; 2] =>
        {
            UntilNext
        }
        "raf" if h.len() >= 108 => {
            // The furthest referenced end is used only by file_check_size_min.
            let mut present = false;
            for entry in h[84..108].as_chunks::<8>().0 {
                if be32(&entry[4..]) != 0 {
                    if be32(entry) < 108 {
                        return None;
                    }
                    present = true;
                }
            }
            if !present {
                return None;
            }
            UntilNext
        }
        "rm" if h.len() >= 18 && h.starts_with(b".RMF\0\0\0\x12\0") && be32(&h[14..]) >= 3 => {
            UntilNext
        }
        "wv" if h.len() >= 32
            && le32(&h[16..]) == 0
            && (32..=len as u64).contains(&(u64::from(le32(&h[4..])) + 8)) =>
        {
            WavPack
        }
        _ => return None,
    };
    Some((key, check))
}

fn icon(kind: &[u8]) -> bool {
    matches!(
        kind,
        b"ICON"
            | b"ICN#"
            | b"icm#"
            | b"icm4"
            | b"icm8"
            | b"ics#"
            | b"ics4"
            | b"ics8"
            | b"is32"
            | b"s8mk"
            | b"icl4"
            | b"icl8"
            | b"il32"
            | b"l8mk"
            | b"ich#"
            | b"ich4"
            | b"ich8"
            | b"ih32"
            | b"h8mk"
            | b"it32"
            | b"t8mk"
            | b"icp4"
            | b"icp5"
            | b"icp6"
            | b"ic07"
            | b"ic08"
            | b"ic09"
            | b"ic10"
            | b"ic11"
            | b"ic12"
            | b"ic13"
            | b"ic14"
            | b"TOC "
            | b"icnV"
    )
}

fn asf(h: &[u8], len: usize) -> Option<(&'static str, Check)> {
    const FILE: &[u8] = b"\xa1\xdc\xab\x8c\x47\xa9\xcf\x11\x8e\xe4\0\xc0\x0c\x20\x53\x65";
    const STREAM: &[u8] = b"\x91\x07\xdc\xb7\xb7\xa9\xcf\x11\x8e\xe6\0\xc0\x0c\x20\x53\x65";
    const AUDIO: &[u8] = b"\x40\x9e\x69\xf8\x4d\x5b\xcf\x11\xa8\xfd\0\x80\x5f\x5c\x44\x2b";
    const VIDEO: &[u8] = b"\xc0\xef\x19\xbc\x4d\x5b\xcf\x11\xa8\xfd\0\x80\x5f\x5c\x44\x2b";
    let count = le32(&h[24..]);
    if !(30..MAX).contains(&le64(&h[16..])) || count < 4 {
        return None;
    }
    let mut pos = 30u64;
    let mut ext = "asf";
    let mut size = None;
    for _ in 0..count {
        if pos + 40 >= h.len() as u64 {
            break;
        }
        let obj = &h[pos as usize..];
        let n = le64(&obj[16..]);
        if !(24..=1 << 63).contains(&n) || (n < 40 && matches!(&obj[..16], FILE | STREAM)) {
            return None;
        }
        match &obj[..16] {
            FILE => {
                let total = le64(obj.get(40..48)?);
                if total < 86 {
                    return None;
                }
                size = Some(total);
            }
            STREAM => match &obj[24..40] {
                AUDIO => ext = "wma",
                VIDEO => ext = "wmv",
                _ => (),
            },
            _ => (),
        }
        // Every object advances at least 24 bytes. The C minimum is the
        // accumulated offset, which must survive the shortened-view recheck.
        pos += n;
        if pos > len as u64 {
            return None;
        }
    }
    if size.is_some_and(|n| n < pos) {
        return None;
    }
    Some((ext, size.map_or(Check::UntilNext, Check::Size)))
}

pub(super) fn marker(r: &mut Reader<'_>, needle: &[u8], grid: Grid) -> io::Result<u64> {
    let block = grid.block as usize;
    let finder = memchr::memmem::Finder::new(needle);
    let mut at = 0;
    while at + needle.len() <= r.len {
        let n = CHUNK.min(r.len - at);
        for i in finder.find_iter(r.bytes(at, n)?) {
            let end = at + i + needle.len();
            if grid.reset_previous && at + i < block && end > block {
                continue;
            }
            // file_dxf.c uses a strict upper bound and only three bytes
            // of lookbehind. A marker ending on a block edge is missed.
            if needle != b"\nEOF" || !end.is_multiple_of(block) {
                return Ok(end as u64);
            }
        }
        at += n - needle.len() + 1;
    }
    Ok(r.len as u64)
}

// Copy only the small current record, including the byte of lookahead
// for callbacks with a strict upper bound. A first-block suffix can be
// cleared before the callback has enough bytes to inspect the record.
pub(super) fn record<const N: usize>(
    r: &mut Reader<'_>,
    at: usize,
    grid: Grid,
) -> io::Result<[u8; N]> {
    let mut h: [u8; N] = r.bytes(at, N)?.try_into().unwrap();
    let block = grid.block as usize;
    if grid.reset_previous && at < block && at + N > block {
        h[..block - at].fill(0);
    }
    Ok(h)
}

fn amr_frame(h: &[u8]) -> Option<usize> {
    const SIZES: [usize; 8] = [13, 14, 16, 18, 20, 21, 27, 32];
    (h[0] & 0x83 == 0 && h[..4] != [0; 4]).then_some(SIZES[usize::from((h[0] >> 3) & 7)])
}

pub(super) fn amr(r: &mut Reader<'_>, grid: Grid) -> io::Result<u64> {
    let mut pos = 6;
    while pos + 4 < r.len {
        let Some(n) = amr_frame(&record::<5>(r, pos, grid)?) else {
            return Ok((pos + 5) as u64);
        };
        pos += n;
    }
    Ok(r.len as u64)
}

pub(super) fn caf(r: &mut Reader<'_>, grid: Grid) -> io::Result<u64> {
    let mut pos = 8u64;
    while pos + 12 < r.len as u64 {
        let chunk = record::<13>(r, pos as usize, grid)?;
        let n = be64(&chunk[4..]);
        if chunk[0] == 0 || n > MAX {
            return Ok(pos + 13);
        }
        pos += 12 + n;
    }
    Ok(r.len as u64)
}

pub(super) fn wavpack(r: &mut Reader<'_>, grid: Grid) -> io::Result<u64> {
    let mut pos = 0u64;
    let block = u64::from(grid.block);
    while pos + 16 <= r.len as u64 {
        let h = record::<16>(r, pos as usize, grid)?;
        pos += if h.starts_with(b"wvpk") {
            8 + u64::from(le32(&h[4..]))
        } else if h.starts_with(b"APETAGEX") {
            32 + u64::from(le32(&h[12..]))
        } else if h.starts_with(b"TAG") {
            128
        } else {
            // DC_CONTINUE while the parsed end lies in the current
            // block. DC_STOP when it is at or before the next block.
            return Ok(pos.next_multiple_of(block) + block);
        };
    }
    Ok(r.len as u64)
}
