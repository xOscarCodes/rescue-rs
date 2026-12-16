//! Raster lengths derived from the image geometry, excluding unrelated
//! storage past the pixel array. Do not generalize these formulas to codecs
//! that use variable-length symbols.
use super::*;

fn number(s: &str) -> Option<u64> {
    let x = s.trim();
    if x.is_empty() || !x.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    x.parse().ok().filter(|&n| (1..=65536).contains(&n))
}

fn thumbnail(b: &[u8]) -> Option<u64> {
    let mut pos = 7;
    for line in b.strip_prefix(b"P7 332\n")?.split_inclusive(|&x| x == 10) {
        pos += line.len();
        let text = std::str::from_utf8(line.strip_suffix(b"\n")?).ok()?;
        if text.starts_with('#') {
            continue;
        }
        let mut values = text.split_ascii_whitespace();
        let width = number(values.next()?)?;
        let height = number(values.next()?)?;
        return (values.next() == Some("255") && values.next().is_none())
            .then_some(pos as u64 + width * height);
    }
    None
}

// Rollei d530flex. The thumbnail has two bytes per pixel, followed by
// groups of eight 10-bit photosites packed into ten bytes.
fn rollei(b: &[u8]) -> Option<u64> {
    let mut pos = 0;
    let mut fields = [None; 5];
    for line in b.split_inclusive(|&x| x == 10) {
        pos += line.len();
        let text = std::str::from_utf8(line.strip_suffix(b"\n")?)
            .ok()?
            .trim_end_matches('\r');
        if pos == line.len() {
            if !text.starts_with("DSC-Image") {
                return None;
            }
            continue;
        }
        if text == "EOHD" {
            let [header, w, h, tw, th] = fields.map(|n| n.unwrap_or(0u64));
            if header < pos as u64
                || !matches!(w, 1316 | 2568)
                || !(1024..=4096).contains(&h)
                || tw == 0
                || th == 0
                || tw > w
                || th > h
                || !(w * h).is_multiple_of(8)
            {
                return None;
            }
            return Some(header + tw * th * 2 + w * h / 8 * 10);
        }
        if let Some((key, x)) = text.split_once('=') {
            let Some(index) = ["HDR", "X  ", "Y  ", "TX ", "TY "]
                .iter()
                .position(|&k| k == key)
            else {
                continue;
            };
            if fields[index].replace(number(x)?).is_some() {
                return None;
            }
        }
    }
    None
}

pub(super) fn end(key: &str, v: &View<'_>) -> End {
    let n = if key == "qkt" {
        // QKTK (QuickTake 100) encodes half the pixels at 4 bits per
        // sample and the other half at 2 bits. QKTN uses a different codec.
        require!(read::<8>(v, 0)? == *b"qktk\0\0\0\x08");
        let h = read::<10>(v, 544)?;
        let (y, x) = (be16(&h), be16(&h[2..]));
        require!(matches!((x.max(y), x.min(y)), (640, 480) | (320, 240)));
        let start = if be16(&h[8..]) == 30 { 738 } else { 736 };
        Some(start + x * y * 3 / 8)
    } else {
        let mut b = vec![0; v.len().min(65536) as usize];
        v.read_at(0, &mut b)?;
        if key == "xv" {
            thumbnail(&b)
        } else {
            rollei(&b)
        }
    };
    Ok(n.filter(|&end| end <= v.len()))
}
