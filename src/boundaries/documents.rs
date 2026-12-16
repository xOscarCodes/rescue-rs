//! Extra structural ends after the registered magic and header checks.
//! A malformed or unsupported layout keeps the underlying estimate.
use crate::View;
use std::io::{self, BufReader, Read, Seek};

mod data;
#[cfg(test)]
mod tests;

type End = io::Result<Option<u64>>;

pub(super) fn boundary(key: &str, v: &View<'_>) -> End {
    match key {
        "3dm" => rhino(v),
        "acb" => colors(v),
        "asl" => styles(v),
        "csh" => shapes(v),
        "db" => data::berkeley(v),
        "dcm" => data::dicom(v),
        "dsstore" => data::finder(v),
        "dta" => data::stata(v),
        "dvi" => dvi(v),
        "sav" => data::spss(v),
        "tz" => data::timezone(v),
        "wks" => lotus(v),
        _ => Ok(None),
    }
}

fn bytes<const N: usize>(v: &View<'_>, at: u64) -> io::Result<[u8; N]> {
    let mut b = [0; N];
    v.read_at(at, &mut b)?;
    Ok(b)
}

fn big(v: &View<'_>, at: u64) -> io::Result<u64> {
    Ok(u32::from_be_bytes(bytes(v, at)?) as u64)
}

fn little(v: &View<'_>, at: u64) -> io::Result<u64> {
    Ok(u32::from_le_bytes(bytes(v, at)?) as u64)
}

fn within(v: &View<'_>, end: u64) -> End {
    Ok((end <= v.len()).then_some(end))
}

fn rhino(v: &View<'_>) -> End {
    let ver = bytes::<8>(v, 24)?;
    let width = match std::str::from_utf8(&ver)
        .ok()
        .and_then(|s| s.trim_start().parse::<u32>().ok())
    {
        Some(2..=5) => 4,
        Some(50..=90) => 8,
        _ => return Ok(None),
    };
    let field = |at| {
        if width == 4 {
            little(v, at)
        } else {
            Ok(u64::from_le_bytes(bytes(v, at)?))
        }
    };
    let mut p = 32;
    for i in 0..65536 {
        let code = little(v, p)?;
        if code == 0 || (i == 0 && code != 1) {
            return Ok(None);
        }
        let len = field(p + 4)?;
        p += 4 + width;
        if code == 0x7fff {
            if i < 2 || len != width || len > v.len() - p {
                return Ok(None);
            }
            return Ok((field(p)? == p + width).then_some(p + width));
        }
        // Short chunk values are inline. Long chunks include any CRC in their length.
        if code & 0x8000_0000 == 0 {
            if len > v.len() - p || len > i64::MAX as u64 {
                return Ok(None);
            }
            p += len;
        }
    }
    Ok(None)
}

fn colors(v: &View<'_>) -> End {
    let mut p = 8;
    for _ in 0..4 {
        p += 4 + 2 * big(v, p)?;
    }
    let count = u16::from_be_bytes(bytes(v, p)?);
    let channels = match u16::from_be_bytes(bytes(v, p + 6)?) {
        0 | 7 => 3,
        2 => 4,
        _ => return Ok(None),
    };
    if count == 0 {
        return Ok(None);
    }
    p += 8;
    for _ in 0..count {
        p += 4 + 2 * big(v, p)? + 6 + channels;
    }
    // Some books specify spot/process mode after the last color.
    if p + 8 <= v.len() && matches!(&bytes(v, p)?, b"spflspot" | b"spflproc") {
        p += 8;
    }
    within(v, p)
}

fn shapes(v: &View<'_>) -> End {
    let count = big(v, 8)?;
    if !(1..=65535).contains(&count) {
        return Ok(None);
    }
    let mut p = 12;
    for _ in 0..count {
        p = (p + 4 + 2 * big(v, p)?).next_multiple_of(4);
        if big(v, p)? != 1 {
            return Ok(None);
        }
        let len = big(v, p + 4)?;
        p += 8;
        let id = bytes::<1>(v, p)?[0] as u64;
        // Pascal ID, bounding box and a path record.
        if id == 0 || len < 1 + id + 16 + 26 || u16::from_be_bytes(bytes(v, p + 1 + id + 16)?) > 8 {
            return Ok(None);
        }
        p += len;
    }
    within(v, p)
}

fn styles(v: &View<'_>) -> End {
    let mut p = 12 + big(v, 8)?; // embedded patterns
    let count = big(v, p)?;
    if !(1..=65536).contains(&count) {
        return Ok(None);
    }
    p += 4;
    for _ in 0..count {
        let len = big(v, p)?;
        if len < 40 || big(v, p + 4)? != 16 {
            return Ok(None);
        }
        p += 4 + len;
    }
    within(v, p)
}

fn lotus(v: &View<'_>) -> End {
    let mut p = 0;
    for i in 0..1_048_576 {
        let [a, b, c, d] = bytes(v, p)?;
        let code = u16::from_le_bytes([a, b]);
        let len = u16::from_le_bytes([c, d]) as u64;
        if code == 1 {
            return Ok((i >= 2 && len == 0).then_some(p + 4));
        }
        if (i == 0) != (code == 0) || code == 0xffff {
            return Ok(None);
        }
        p += 4 + len;
    }
    Ok(None)
}

// Follow opcodes so embedded special data cannot masquerade as POST_POST.
fn dvi(v: &View<'_>) -> End {
    let preamble = bytes::<15>(v, 0)?;
    let mut r = BufReader::new(v.suffix(0)?);
    r.seek_relative(15 + preamble[14] as i64)?;
    let mut page = u32::MAX;
    let mut pages = 0;
    let mut open = false;
    let mut post = None;
    for _ in 0..8_388_608 {
        let mut op = [0];
        r.read_exact(&mut op)?;
        let skip = match op[0] {
            138 => 0,
            139 if !open && post.is_none() => {
                let at = r.stream_position()? - 1;
                let mut body = [0; 44];
                r.read_exact(&mut body)?;
                if at > i32::MAX as u64 || body[40..] != page.to_be_bytes() {
                    return Ok(None);
                }
                page = at as u32;
                pages += 1;
                open = true;
                0
            }
            140 if open => {
                open = false;
                0
            }
            243..=246 => {
                r.seek_relative(i64::from(op[0] - 242) + 12)?;
                let mut names = [0; 2];
                r.read_exact(&mut names)?;
                names[0] as i64 + names[1] as i64
            }
            248 if !open && pages > 0 && post.is_none() => {
                post = Some(r.stream_position()? - 1);
                let mut body = [0; 28];
                r.read_exact(&mut body)?;
                if body[..4] != page.to_be_bytes()
                    || body[4..16] != preamble[2..14]
                    || u16::from_be_bytes([body[26], body[27]]) as usize != pages
                {
                    return Ok(None);
                }
                0
            }
            249 => {
                let mut pointer = [0; 4];
                r.read_exact(&mut pointer)?;
                let mut trailer = [0; 5];
                r.read_exact(&mut trailer)?;
                if Some(u32::from_be_bytes(pointer) as u64) != post
                    || trailer != [2, 223, 223, 223, 223]
                {
                    return Ok(None);
                }
                let start = r.stream_position()?;
                let mut end = start;
                while end < v.len() && bytes::<1>(v, end)? == [223] {
                    end += 1;
                    if end - start > 4096 {
                        return Ok(None);
                    }
                }
                return Ok(end.is_multiple_of(4).then_some(end));
            }
            _ if !open => return Ok(None),
            0..=127 | 141 | 142 | 147 | 152 | 161 | 166 | 171..=234 => 0,
            128..=131 => i64::from(op[0] - 127),
            132 | 137 => 8,
            133..=136 => i64::from(op[0] - 132),
            143..=146 => i64::from(op[0] - 142),
            148..=151 => i64::from(op[0] - 147),
            153..=156 => i64::from(op[0] - 152),
            157..=160 => i64::from(op[0] - 156),
            162..=165 => i64::from(op[0] - 161),
            167..=170 => i64::from(op[0] - 166),
            235..=238 => i64::from(op[0] - 234),
            239..=242 => {
                let mut n = [0; 4];
                r.read_exact(&mut n[usize::from(242 - op[0])..])?;
                i64::from(u32::from_be_bytes(n))
            }
            _ => return Ok(None),
        };
        if skip > 0 {
            r.seek_relative(skip)?;
        }
    }
    Ok(None)
}
