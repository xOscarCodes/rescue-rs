//! Explicit framing for HTTP cache entries and trimmed NTR game images.
use crate::View;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};

type Reader<'a> = BufReader<View<'a>>;

fn line(r: &mut Reader<'_>, remaining: &mut u64) -> io::Result<Option<Vec<u8>>> {
    let mut data = Vec::new();
    let n = r
        .take((*remaining).min(8192))
        .read_until(b'\n', &mut data)?;
    *remaining -= n as u64;
    if !data.ends_with(b"\r\n") {
        return Ok(None);
    }
    data.truncate(n - 2);
    if data.iter().any(|&b| b != 9 && !(32..127).contains(&b)) {
        return Ok(None);
    }
    Ok(Some(data))
}

fn field(b: &[u8]) -> Option<(&str, &str)> {
    let (name, value) = std::str::from_utf8(b).ok()?.split_once(':')?;
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_\x60|~".contains(&b))
    {
        return None;
    }
    Some((name, value.trim_matches([' ', '\t'])))
}

pub(super) fn http(v: &View<'_>) -> io::Result<Option<u64>> {
    let mut r = BufReader::new(v.clone());
    let mut limit = 65536;
    if line(&mut r, &mut limit)?.as_deref() != Some(b"HTTP/1.1 200 OK") {
        return Ok(None);
    }
    let mut length = None;
    let mut chunks = false;
    loop {
        let Some(data) = line(&mut r, &mut limit)? else {
            return Ok(None);
        };
        if data.is_empty() {
            break;
        }
        let Some((k, x)) = field(&data) else {
            return Ok(None);
        };
        if k.eq_ignore_ascii_case("content-length") {
            if length.is_some() || chunks || !x.bytes().all(|b| b.is_ascii_digit()) {
                return Ok(None);
            }
            let Ok(n) = x.parse::<u64>() else {
                return Ok(None);
            };
            length = Some(n);
        }
        if k.eq_ignore_ascii_case("transfer-encoding") {
            if length.is_some() || chunks || !x.eq_ignore_ascii_case("chunked") {
                return Ok(None);
            }
            chunks = true;
        }
    }
    if let Some(n) = length {
        return Ok(r
            .stream_position()?
            .checked_add(n)
            .filter(|&end| end <= v.len()));
    }
    if !chunks {
        return Ok(None);
    }
    // Seek over each opaque payload. Bound both header I/O and random seeks.
    let mut metadata = 1 << 20;
    for _ in 0..65536 {
        let Some(data) = line(&mut r, &mut metadata)? else {
            return Ok(None);
        };
        // Chunk extensions are left for the fallback reader.
        if data.is_empty() || !data.iter().all(u8::is_ascii_hexdigit) {
            return Ok(None);
        }
        let Ok(n) = u64::from_str_radix(std::str::from_utf8(&data).unwrap(), 16) else {
            return Ok(None);
        };
        if n == 0 {
            loop {
                let Some(trailer) = line(&mut r, &mut limit)? else {
                    return Ok(None);
                };
                if trailer.is_empty() {
                    return Ok(Some(r.stream_position()?));
                }
                let Some((key, _)) = field(&trailer) else {
                    return Ok(None);
                };
                if key.eq_ignore_ascii_case("content-length")
                    || key.eq_ignore_ascii_case("transfer-encoding")
                {
                    return Ok(None);
                }
            }
        }
        let Some(next) = r
            .stream_position()?
            .checked_add(n)
            .filter(|&at| at <= v.len())
        else {
            return Ok(None);
        };
        r.seek(SeekFrom::Start(next))?;
        if line(&mut r, &mut metadata)?.as_deref() != Some(b"") {
            return Ok(None);
        }
    }
    Ok(None)
}

fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0xffff;
    for b in data {
        crc ^= *b as u16;
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xa001
            } else {
                crc >> 1
            };
        }
    }
    crc
}

// NTR header, as documented in GBATEK. The used ROM size excludes filler
// to the next cartridge capacity. TWL has a separate extended region.
pub(super) fn nds(v: &View<'_>) -> io::Result<Option<u64>> {
    let mut h = [0; 0x160];
    v.read_at(0, &mut h)?;
    let n = |i: usize| u32::from_le_bytes(h[i..i + 4].try_into().unwrap()) as u64;
    let end = n(128);
    let header = n(132);
    if h[18] != 0
        || header < 0x160
        || header >= end
        || end > v.len()
        || crc16(&h[..0x15e]).to_le_bytes() != h[0x15e..]
        || crc16(&h[0xc0..0x15c]).to_le_bytes() != h[0x15c..0x15e]
    {
        return Ok(None);
    }
    for (at, sz) in [(32, 44), (48, 60), (64, 68), (72, 76), (80, 84), (88, 92)] {
        let (pos, size) = (n(at), n(sz));
        if size == 0 && at >= 64 {
            continue;
        }
        if pos < header || size == 0 || pos + size > end {
            return Ok(None);
        }
    }
    if n(32) < n(48) + n(60) && n(48) < n(32) + n(44) {
        return Ok(None);
    }
    if n(104) != 0 && (n(104) < header || n(104) + 0x840 > end) {
        return Ok(None);
    }
    Ok(Some(end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cancel, Integrity, catalog};
    use std::io::Write;
    fn check(key: &str, data: &[u8]) -> (u64, Integrity) {
        let mut f = tempfile::tempfile().unwrap();
        f.write_all(data).unwrap();
        let cancel = Cancel::default();
        let v = View::new(&f, 0, data.len() as u64, &cancel).unwrap();
        let sig = catalog::signatures(&crate::Options {
            extended: true,
            ..Default::default()
        })
        .unwrap()
        .into_iter()
        .find(|s| s.key == key && data[s.offset..].starts_with(&s.magic))
        .unwrap();
        let found = catalog::probe(&sig, &v).unwrap().unwrap();
        (found.size, found.integrity)
    }
    #[test]
    fn framing_requires_an_unambiguous_complete_response() {
        let prefix = "HTTP/1.1 200 OK\r\nDate: Fri, 20 Jun 2025 10:00:00 GMT\r\n";
        for content in [
            "CONTENT-length: 5\r\n\r\nhello",
            "Transfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\nTest: x\r\n\r\n",
        ] {
            let msg = format!("{prefix}{content}");
            assert_eq!(
                check("http", format!("{msg}tail").as_bytes()),
                (msg.len() as u64, Integrity::Structural)
            );
            assert_eq!(
                check("http", &msg.as_bytes()[..msg.len() - 1]).1,
                Integrity::Estimated
            );
        }
        for content in [
            "Content-Length: 3\r\nContent-length: 3\r\n\r\nabc",
            "Content-Length: 18446744073709551615\r\n\r\n",
            "Transfer-Encoding: chunked\r\nContent-length: 1\r\n\r\n0\r\n\r\n",
            "Transfer-Encoding: chunked\r\n\r\n2\r\n1\r\n0\r\n\r\n",
        ] {
            assert_eq!(
                check("http", format!("{prefix}{content}").as_bytes()).1,
                Integrity::Estimated
            );
        }
    }
    #[test]
    fn nds_trims_capacity_only_if_both_crcs_and_regions_agree() {
        let mut b = vec![0; 4096];
        b[192..198].copy_from_slice(&[0x24, 0xff, 0xae, 0x51, 0x69, 0x9a]);
        for (i, n) in [
            (32, 512u32),
            (44, 512),
            (48, 1024),
            (60, 512),
            (128, 2048),
            (132, 512),
        ] {
            b[i..i + 4].copy_from_slice(&n.to_le_bytes());
        }
        for (a, z) in [(0xc0, 0x15c), (0, 0x15e)] {
            let crc = crc16(&b[a..z]);
            b[z..z + 2].copy_from_slice(&crc.to_le_bytes());
        }
        assert_eq!(check("nds", &b), (2048, Integrity::Structural));
        b[4] ^= 1;
        assert_eq!(check("nds", &b).1, Integrity::Estimated);
        b[60..64].copy_from_slice(&2048u32.to_le_bytes());
        let crc = crc16(&b[..0x15e]);
        b[0x15e..0x160].copy_from_slice(&crc.to_le_bytes());
        assert_eq!(check("nds", &b).1, Integrity::Estimated);
    }
}
