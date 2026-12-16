//! Label decisions for truncated streams. See TestDisk file_{caf,gz,mov,
//! mp3,ogg,riff}.c (GPL-2.0-or-later, see NOTICE). None of these callbacks
//! establishes the integrity of an incomplete file.
use super::{FileLabel, View, io, window};
use flate2::{Decompress, FlushDecompress, Status};

const BLOCK: u64 = 65536;

// The native audio parser requires seven bytes of lookahead. The reference
// advances on just three bytes of a new, non-free-format MPEG audio frame.
// A fourth byte of an Ogg magic also starts a page (zero version in padding).
pub(super) fn incomplete_frame(v: &View<'_>, label: &FileLabel) -> io::Result<bool> {
    if label.family == "mp3"
        && let Some(end) = label.size
    {
        if end < 287 {
            return Ok(true);
        }
        if (3..7).contains(&v.len().saturating_sub(end))
            && (end % BLOCK < BLOCK - 16 || end / BLOCK < (v.len() - 1) / BLOCK)
        {
            let mut h = [0; 3];
            v.read_at(end, &mut h)?;
            return Ok(h[0] == 0xff
                && h[1] & 0xe0 == 0xe0
                && h[1] & 0x18 != 8
                && matches!(h[1] & 6, 2 | 4)
                && (1..=14).contains(&(h[2] >> 4))
                && h[2] & 12 != 12);
        }
    }
    if label.family == "ogg" && v.len() <= BLOCK - 282 && v.len() >= 31 {
        let mut tail = [0; 4];
        v.read_at(v.len() - 4, &mut tail)?;
        if &tail == b"OggS" {
            // Don't treat a magic inside page data as another page.
            let data = window(v)?;
            let mut b = data.as_slice();
            while b.len() >= 27 && b.starts_with(b"OggS\0") {
                let end = 27 + usize::from(b[26]);
                let Some(lacing) = b.get(27..end) else {
                    return Ok(false);
                };
                let size = end + lacing.iter().map(|&n| usize::from(n)).sum::<usize>();
                let Some(rest) = b.get(size..) else {
                    return Ok(false);
                };
                b = rest;
            }
            return Ok(b == b"OggS");
        }
    }
    Ok(false)
}

// data_check_mov stops at an unknown atom or a partial type field.
// The existing PhotoRec atom walker leaves "next" at the end of the
// last recognized box even on a stop. Only that end has to fit here.
pub(super) fn atoms(v: &View<'_>) -> io::Result<bool> {
    if v.len() > BLOCK {
        return Ok(false);
    }
    let mut next = 0;
    crate::compat::paranoid_no::mov_continuation(v, &mut next)?;
    Ok((1..=v.len()).contains(&next))
}

// data_check_caf decrements its calculated end when a zero chunk ID
// follows the last chunk, including a zero supplied by the padded block.
pub(super) fn caf(v: &View<'_>) -> io::Result<bool> {
    if v.len() > BLOCK {
        return Ok(false);
    }
    let mut b = window(v)?;
    b.resize(BLOCK as usize, 0);
    let mut pos = 8usize;
    while pos + 12 < b.len() {
        if b[pos] == 0 {
            pos -= 1;
            break;
        }
        let size = u64::from_be_bytes(b[pos + 4..pos + 12].try_into().unwrap());
        if size > (1 << 41) - 1 {
            return Ok(true);
        }
        if size > BLOCK {
            return Ok(false);
        }
        pos += 12 + size as usize;
    }
    Ok((20..=v.len()).contains(&(pos as u64)))
}

// check_riff_list reads each 12-byte chunk header, without requiring
// that the payload of the final chunk is present. Bound depth as in C.
pub(super) fn avi(v: &View<'_>) -> io::Result<bool> {
    if v.len() > BLOCK {
        return Ok(false);
    }
    let b = window(v)?;
    if b.get(8..12) != Some(b"AVI ") {
        return Ok(false);
    }
    let end = 8 + u64::from(u32::from_le_bytes(b[4..8].try_into().unwrap()));
    Ok(end >= 12 && riff_list(&b, 12, end, 1))
}

fn riff_list(b: &[u8], mut pos: u64, end: u64, depth: u8) -> bool {
    if depth > 5 {
        return true;
    }
    while pos < end {
        if pos + 12 > b.len() as u64 {
            return false;
        }
        let h = &b[pos as usize..];
        let next = pos + 8 + u64::from(u32::from_le_bytes(h[4..8].try_into().unwrap()));
        if next > end || (h.starts_with(b"LIST") && !riff_list(b, pos + 12, next, depth + 1)) {
            return false;
        }
        pos = next.next_multiple_of(2);
    }
    true
}

// Like header_check_gz, inflate at most 4095 output bytes from the first
// block. If the output limit was reached, upstream installs no size check.
// Otherwise it expects an eight-byte footer after the compressed stream.
pub(super) fn gzip(v: &View<'_>) -> io::Result<Option<(&'static str, bool)>> {
    let mut b = window(v)?;
    b.resize(BLOCK as usize, 0);
    let flags = b[3];
    if flags & 0xe0 != 0 {
        return Ok(None);
    }
    let mut start = 10;
    if flags & 4 != 0 {
        if &b[12..16] == b"BC\x02\0" {
            return Ok(None);
        }
        start += 2 + usize::from(u16::from_le_bytes([b[10], b[11]]));
    }
    for bit in [8, 16] {
        if flags & bit != 0 {
            let Some(len) = b.get(start..512).and_then(|s| memchr::memchr(0, s)) else {
                return Ok(None);
            };
            start += len + 1;
        }
    }
    if flags & 2 != 0 {
        start += 2;
    }
    if start >= 512 {
        return Ok(None);
    }
    let mut decoder = Decompress::new(false);
    let mut out = [0u8; 4095];
    let Ok(status) = decoder.decompress(&b[start..], &mut out, FlushDecompress::None) else {
        return Ok(None);
    };
    let n = decoder.total_out() as usize;
    if n < 16 {
        return Ok(None);
    }
    let end = start + decoder.total_in() as usize;
    let checked = if n == out.len() || end == b.len() {
        true
    } else if status != Status::StreamEnd {
        false
    } else if end as u64 + 8 <= v.len() {
        true
    } else {
        // file_gz.c feeds zlib one byte at a time with a one-byte
        // output buffer. If the last input byte completes a match and
        // the end marker, zlib finishes draining the match with input
        // still available. The callback then skips its footer check.
        // Replay up to that final byte to detect buffered output.
        let mut previous = Decompress::new(false);
        let mut scratch = [0; 4095];
        end > start
            && previous
                .decompress(&b[start..end - 1], &mut scratch, FlushDecompress::None)
                .is_ok()
            && previous.total_out() + 1 < decoder.total_out()
    };
    let data = &out[..n];
    let ext = if data.starts_with(b"PVP ") {
        "pvp"
    } else if data.starts_with(b"RDX2") {
        "RData"
    } else if data.starts_with(b"<?xml version=") {
        "xml.gz"
    } else if data.starts_with(b"<SCRIBUS") {
        "sla.gz"
    } else if data.get(257..265) == Some(b"ustar  \0") && n > 272 {
        "tar.gz"
    } else {
        "gz"
    };
    Ok(Some((ext, checked)))
}
