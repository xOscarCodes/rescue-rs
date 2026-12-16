//! Additional structural lengths for otherwise estimated files.
use crate::View;
use std::io::{self, BufRead, BufReader, Read};

type Probe = io::Result<Option<u64>>;

macro_rules! require {
    ($condition:expr) => {
        if !$condition {
            return Ok(None);
        }
    };
}

mod containers;
mod records;
#[cfg(test)]
mod tests;

fn read<const N: usize>(v: &View<'_>, at: u64) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    v.read_at(at, &mut bytes)?;
    Ok(bytes)
}

fn le16(b: &[u8]) -> u64 {
    u16::from_le_bytes(b[..2].try_into().unwrap()).into()
}
fn le32(b: &[u8]) -> u64 {
    u32::from_le_bytes(b[..4].try_into().unwrap()).into()
}
fn be16(b: &[u8]) -> u64 {
    u16::from_be_bytes(b[..2].try_into().unwrap()).into()
}
fn be32(b: &[u8]) -> u64 {
    u32::from_be_bytes(b[..4].try_into().unwrap()).into()
}
fn be64(b: &[u8]) -> u64 {
    u64::from_be_bytes(b[..8].try_into().unwrap())
}

pub(super) fn boundary(key: &str, v: &View<'_>) -> Probe {
    let end = match key {
        "xar" => containers::xar(v),
        "mat" => containers::mat(v),
        "plist" => records::plist(v),
        "it" => records::tracker(v),
        "kdbx" => records::kdbx(v),
        "apple" => apple(v),
        "cp" => szdd(v),
        "binvox" => binvox(v),
        _ => return Ok(None),
    }?;
    Ok(end.filter(|&n| n > 0 && n <= v.len()))
}

// AppleDouble version 2, RFC 1740. Descriptors can be out of order.
fn apple(v: &View<'_>) -> Probe {
    let h = read::<26>(v, 0)?;
    let count = be16(&h[24..]);
    require!(h[..8] == *b"\0\x05\x16\x07\0\x02\0\0" && (1..=4096).contains(&count));
    let mut ranges = Vec::new();
    let mut end = 26 + 12 * count;
    for i in 0..count {
        let d = read::<12>(v, 26 + 12 * i)?;
        let start = be32(&d[4..]);
        let len = be32(&d[8..]);
        require!(be32(&d) != 0);
        if len != 0 {
            ranges.push((start, start + len));
        }
    }
    require!(!ranges.is_empty());
    ranges.sort_unstable();
    for (start, stop) in ranges {
        require!(start >= end);
        end = stop;
    }
    Ok(Some(end))
}

// SZDD mode A. Count the output represented by literals and LZSS
// backreferences. No dictionary or expanded payload is needed.
fn szdd(v: &View<'_>) -> Probe {
    let h = read::<14>(v, 0)?;
    let mut left = le32(&h[10..]);
    require!(&h[..9] == b"SZDD\x88\xf0\x27\x33A" && (1..=64 << 20).contains(&left));
    let mut input = BufReader::new(v.suffix(14)?);
    let mut pos = 14;
    while left > 0 {
        let mut flags = [0];
        input.read_exact(&mut flags)?;
        pos += 1;
        for bit in 0..8 {
            let literal = flags[0] & (1 << bit) != 0;
            let n = if literal { 1 } else { 2 };
            let mut token = [0; 2];
            input.read_exact(&mut token[..n])?;
            pos += n as u64;
            let len = if literal {
                1
            } else {
                u64::from(token[1] & 15) + 3
            };
            require!(len <= left);
            left -= len;
            if left == 0 {
                break;
            }
        }
    }
    Ok(Some(pos))
}

fn binvox(v: &View<'_>) -> Probe {
    let mut input = BufReader::new(v.suffix(0)?.take(4096));
    let mut line = Vec::new();
    let mut count = 0u64;
    let mut pos = 0;
    for expected in ["#binvox", "dim", "translate", "scale", "data"] {
        line.clear();
        pos += input.read_until(b'\n', &mut line)? as u64;
        require!(line.last() == Some(&b'\n'));
        let Ok(text) = std::str::from_utf8(&line) else {
            return Ok(None);
        };
        let mut fields = text.split_ascii_whitespace();
        require!(fields.next() == Some(expected));
        match expected {
            "#binvox" => require!(fields.next() == Some("1")),
            "dim" => {
                count = 1;
                for _ in 0..3 {
                    let Some(d) = fields.next().and_then(|s| s.parse::<u32>().ok()) else {
                        return Ok(None);
                    };
                    require!((1..=65536).contains(&d));
                    count *= u64::from(d);
                }
            }
            "translate" | "scale" => {
                for _ in 0..if expected == "scale" { 1 } else { 3 } {
                    require!(
                        fields
                            .next()
                            .and_then(|s| s.parse::<f64>().ok())
                            .is_some_and(f64::is_finite)
                    );
                }
            }
            _ => {}
        }
        require!(fields.next().is_none());
    }
    let mut input = BufReader::new(v.suffix(pos)?);
    for _ in 0..(16 << 20) {
        let mut pair = [0; 2];
        input.read_exact(&mut pair)?;
        let run = u64::from(pair[1]);
        require!(pair[0] <= 1 && run > 0 && run <= count);
        count -= run;
        pos += 2;
        if count == 0 {
            return Ok(Some(pos));
        }
    }
    Ok(None)
}
