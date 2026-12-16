//! Standalone TGA 2.0 detector for a known candidate start. TGA has no unique
//! leading magic. Do not scan for its short image-type fields in arbitrary data.
use crate::View;
use std::io::{self, BufReader, Read};

// The TGA 2.0 footer starts with extension-area and developer-directory offsets.
// This subset requires both absent and the footer immediately after the raster.
const FOOTER: &[u8; 26] = b"\0\0\0\0\0\0\0\0TRUEVISION-XFILE.\0";
const MAX_PACKETS: u64 = 1_000_000;

/// Return the exact byte length for an unpaletted 8-bit grayscale or 24/32-bit
/// true-color TGA. The view may also contain unrelated bytes after the image.
/// Reject truncation rather than accepting a partial file on such a weak header.
pub(crate) fn size(v: &View<'_>) -> io::Result<Option<u64>> {
    let mut h = [0; 18];
    if v.len() < (h.len() + FOOTER.len()) as u64 {
        return Ok(None);
    }
    v.read_at(0, &mut h)?;
    // No color map, no interleaving. The two orientation bits are unrestricted.
    if h[1] != 0 || h[3..8] != [0; 5] || h[17] & 0xc0 != 0 {
        return Ok(None);
    }
    let pixel_bytes = match (h[2], h[16], h[17] & 15) {
        (3 | 11, 8, 0) => 1,
        (2 | 10, 24, 0) => 3,
        (2 | 10, 32, 0 | 8) => 4,
        _ => return Ok(None),
    };
    let width = u64::from(u16::from_le_bytes([h[12], h[13]]));
    let height = u64::from(u16::from_le_bytes([h[14], h[15]]));
    let start = 18 + u64::from(h[0]); // Optional image identification string.
    let limit = v.len() - FOOTER.len() as u64;
    if width == 0 || height == 0 || start > limit {
        return Ok(None);
    }
    // Both dimensions are 16-bit values. The largest raw size fits in u64.
    let end = if h[2] < 10 {
        start + width * height * pixel_bytes
    } else {
        let min_packets = width.div_ceil(128) * height;
        if min_packets > MAX_PACKETS || min_packets * (pixel_bytes + 1) > limit - start {
            return Ok(None);
        }
        let mut input = BufReader::new(v.suffix(start)?);
        let mut pos = start;
        let mut packets = 0;
        let mut scratch = [0; 128 * 4];
        for _ in 0..height {
            let mut left = width;
            while left != 0 {
                if packets >= MAX_PACKETS || pos >= limit {
                    return Ok(None);
                }
                packets += 1;
                input.read_exact(&mut scratch[..1])?;
                let count = u64::from(scratch[0] & 127) + 1;
                // Restrict both repeated and literal packets to one scanline.
                if count > left {
                    return Ok(None);
                }
                let bytes = if scratch[0] & 128 != 0 { 1 } else { count } * pixel_bytes;
                pos += 1 + bytes;
                if pos > limit {
                    return Ok(None);
                }
                input.read_exact(&mut scratch[..bytes as usize])?;
                left -= count;
            }
        }
        pos
    };
    if end > limit {
        return Ok(None);
    }
    let mut footer = [0; FOOTER.len()];
    v.read_at(end, &mut footer)?;
    Ok((&footer == FOOTER).then_some(end + FOOTER.len() as u64))
}

#[cfg(test)]
mod tests;
