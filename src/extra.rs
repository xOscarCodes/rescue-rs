//! Additional structured carvers. All offsets here are relative to the candidate.
use crate::{Extent, Integrity, Signature, View};
use std::io;
type Probe = io::Result<Option<Extent>>;
const RULES: &[(&str, &[u8], &str)] = &[
    ("tif", b"II*\0", "TIFF image"),
    ("tif", b"MM\0*", "TIFF image"),
    ("aif", b"FORM", "AIFF audio and IFF images"),
    ("au", b".snd", "Sun/NeXT audio"),
    ("mid", b"MThd", "Standard MIDI sequence"),
    ("cab", b"MSCF\0\0\0\0", "Microsoft Cabinet"),
    ("ogg", b"OggS\0\x02", "Ogg audio/video"),
    ("ico", b"\0\0\x01\0", "Windows icon"),
    ("psd", b"8BPS\0\x01", "Photoshop document"),
    ("qoi", b"qoif", "Quite OK Image"),
];
pub fn signatures() -> impl Iterator<Item = Signature> {
    RULES
        .iter()
        .filter(|(_, magic, _)| !magic.is_empty())
        .map(|(k, m, _)| Signature {
            key: k.to_string(),
            offset: 0,
            magic: m.to_vec(),
            structured: true,
        })
}
pub fn description(key: &str) -> Option<&'static str> {
    RULES.iter().find(|r| r.0 == key).map(|r| r.2)
}
fn read<const N: usize>(v: &View<'_>, p: u64) -> io::Result<[u8; N]> {
    let mut b = [0; N];
    v.read_at(p, &mut b)?;
    Ok(b)
}
fn le16(b: &[u8]) -> u64 {
    u16::from_le_bytes(b[..2].try_into().unwrap()) as u64
}
fn le32(b: &[u8]) -> u64 {
    u32::from_le_bytes(b[..4].try_into().unwrap()) as u64
}
fn be16(b: &[u8]) -> u64 {
    u16::from_be_bytes(b[..2].try_into().unwrap()) as u64
}
fn be32(b: &[u8]) -> u64 {
    u32::from_be_bytes(b[..4].try_into().unwrap()) as u64
}
fn found(v: &View<'_>, ext: &str, size: u64) -> Probe {
    if size > v.len() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(Some(Extent {
        extension: ext.into(),
        size,
        integrity: Integrity::Structural,
    }))
}
pub fn probe(key: &str, v: &View<'_>) -> Probe {
    match key {
        "tif" => tiff(v),
        "ogg" => ogg(v),
        "psd" => psd(v),
        "qoi" => qoi(v),
        "aif" => {
            let b = read::<12>(v, 0)?;
            let ext = match &b[8..] {
                b"AIFF" => "aif",
                b"AIFC" => "aifc",
                b"ILBM" | b"PBM " => "iff",
                _ => return Ok(None),
            };
            let end = be32(&b[4..]) + 8;
            let mut p = 12;
            let mut body = false;
            let mut header = false;
            for _ in 0..65536 {
                if p >= end {
                    break;
                }
                let h = read::<8>(v, p)?;
                let len = be32(&h[4..]);
                p += 8 + len + (len & 1);
                match &h[..4] {
                    b"COMM" if len >= 18 && ext != "iff" => header = true,
                    b"SSND" if len >= 8 && ext != "iff" => body = true,
                    b"BMHD" if len >= 20 && ext == "iff" => header = true,
                    b"BODY" if len > 0 && ext == "iff" => body = true,
                    _ => {}
                }
            }
            if p != end || !body || !header {
                return Ok(None);
            }
            found(v, ext, p)
        }
        "au" => {
            let b = read::<24>(v, 0)?;
            let p = be32(&b[4..]);
            let n = be32(&b[8..]);
            if p < 24
                || !p.is_multiple_of(4)
                || n == 0
                || n == u32::MAX as u64
                || !(1..=27).contains(&be32(&b[12..]))
                || !(1000..=768000).contains(&be32(&b[16..]))
                || !(1..=128).contains(&be32(&b[20..]))
            {
                return Ok(None);
            }
            found(v, key, p + n)
        }
        "mid" => {
            let b = read::<14>(v, 0)?;
            let fmt = be16(&b[8..]);
            let n = be16(&b[10..]);
            if be32(&b[4..]) != 6
                || fmt > 2
                || n == 0
                || (fmt == 0 && n != 1)
                || be16(&b[12..]) == 0
            {
                return Ok(None);
            }
            let mut p = 14;
            for _ in 0..n {
                let h = read::<8>(v, p)?;
                let len = be32(&h[4..]);
                if &h[..4] != b"MTrk" || len < 4 {
                    return Ok(None);
                }
                p += 8 + len;
                if read::<3>(v, p - 3)? != [255, 47, 0] {
                    return Ok(None);
                }
            }
            found(v, key, p)
        }
        "cab" => {
            let b = read::<36>(v, 0)?;
            let len = le32(&b[8..]);
            let table = le32(&b[16..]);
            if b[24..26] != [3, 1]
                || le32(&b[12..]) != 0
                || le32(&b[20..]) != 0
                || table < 44
                || table + 17 > len
                || le16(&b[26..]) == 0
                || le16(&b[28..]) == 0
            {
                return Ok(None);
            }
            found(v, key, len)
        }
        "ico" => {
            let n = le16(&read::<2>(v, 4)?);
            if !(1..=512).contains(&n) {
                return Ok(None);
            }
            let start = 6 + 16 * n;
            let mut end = start;
            for i in 0..n {
                let b = read::<16>(v, 6 + 16 * i)?;
                let offset = le32(&b[12..]);
                let size = le32(&b[8..]);
                if b[3] != 0 || offset < start || size < 16 || le16(&b[4..]) > 1 {
                    return Ok(None);
                }
                let h = read::<8>(v, offset)?;
                if &h != b"\x89PNG\r\n\x1a\n" && !matches!(le32(&h), 12 | 40 | 52 | 56 | 108 | 124)
                {
                    return Ok(None);
                }
                end = end.max(offset + size)
            }
            found(v, key, end)
        }
        _ if crate::media::description(key).is_some() => crate::media::probe(key, v),
        _ if crate::translated::description(key).is_some() => crate::translated::probe(key, v),
        _ => crate::formats::probe(key, v),
    }
}
// Classic TIFF, both byte orders, including strip and tile tables. Never load
// a pixel plane. Tags and image directory chains each have independent bounds.
fn tiff(v: &View<'_>) -> Probe {
    let head = read::<8>(v, 0)?;
    let little = head[0] == b'I';
    let u16 = if little { le16 } else { be16 };
    let u32 = if little { le32 } else { be32 };
    let mut p = u32(&head[4..]);
    let mut end = 8;
    let mut visited = std::collections::BTreeSet::new();
    while p != 0 {
        if p < 8 || visited.len() >= 128 || !visited.insert(p) {
            return Ok(None);
        }
        let count = u16(&read::<2>(v, p)?);
        if count == 0 || count > 4096 {
            return Ok(None);
        }
        let mut offsets = vec![];
        let mut sizes = vec![];
        let mut dims = [false; 2];
        let mut entries = vec![0; (count * 12 + 4) as usize];
        v.read_at(p + 2, &mut entries)?;
        end = end.max(p + 6 + 12 * count);
        for (i, b) in entries.as_chunks::<12>().0.iter().enumerate() {
            let tag = u16(b);
            let typ = u16(&b[2..]);
            let n = u32(&b[4..]);
            let unit = match typ {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 | 13 => 4,
                5 | 10 | 12 => 8,
                _ => return Ok(None),
            };
            let bytes = n * unit;
            let pos = if bytes > 4 {
                let addr = u32(&b[8..]);
                if addr < 8 {
                    return Ok(None);
                }
                end = end.max(addr + bytes);
                addr
            } else {
                p + 10 + i as u64 * 12
            };
            if matches!(tag, 256 | 257 | 273 | 279 | 324 | 325 | 513 | 514) {
                if !matches!(typ, 3 | 4) || n == 0 || n > 65536 {
                    return Ok(None);
                }
                if matches!(tag, 256 | 257) {
                    dims[(tag - 256) as usize] = n == 1
                        && if typ == 3 {
                            u16(&b[8..]) > 0
                        } else {
                            u32(&b[8..]) > 0
                        };
                    continue;
                }
                let target = if matches!(tag, 273 | 324 | 513) {
                    &mut offsets
                } else {
                    &mut sizes
                };
                if !target.is_empty() {
                    return Ok(None);
                }
                let mut raw = vec![0; bytes as usize];
                v.read_at(pos, &mut raw)?;
                for chunk in raw.chunks_exact(unit as usize) {
                    target.push(if unit == 2 { u16(chunk) } else { u32(chunk) })
                }
            }
        }
        if dims != [true, true] || offsets.is_empty() || offsets.len() != sizes.len() {
            return Ok(None);
        }
        for (pos, n) in offsets.into_iter().zip(sizes) {
            if pos < 8 || n == 0 {
                return Ok(None);
            }
            end = end.max(pos + n)
        }
        p = u32(&entries[entries.len() - 4..]);
    }
    if visited.is_empty() {
        return Ok(None);
    }
    found(v, "tif", end)
}
// RFC 3533 grouping. Each logical stream has its own page sequence and
// lacing state. All BOS pages precede data pages. Stop once all streams end
// so an adjacent file with its own BOS remains an independent candidate.
fn ogg(v: &View<'_>) -> Probe {
    let mut p = 0;
    let mut streams = std::collections::BTreeMap::new();
    let mut live = 0;
    let mut extension = "ogg";
    let mut headers = true;
    let mut buf = vec![0; 27 + 255 + 255 * 255];
    for _ in 0..1_000_000 {
        v.read_at(p, &mut buf[..27])?;
        let flags = buf[5];
        let serial = le32(&buf[14..]);
        let bos = flags & 2 != 0;
        let eos = flags & 4 != 0;
        let n = buf[26] as usize;
        if &buf[..5] != b"OggS\0" || flags > 7 || (n == 0 && (!eos || bos)) {
            return Ok(None);
        }
        if bos {
            if !headers
                || streams.len() >= 1024
                || streams.insert(serial, Some((0, false))).is_some()
            {
                return Ok(None);
            }
            live += 1;
        } else {
            headers = false;
        }
        let Some(Some((sequence, continued))) = streams.get_mut(&serial) else {
            return Ok(None);
        };
        if le32(&buf[18..]) != *sequence || (flags & 1 != 0) != *continued {
            return Ok(None);
        }
        *sequence += 1;
        v.read_at(p + 27, &mut buf[27..27 + n])?;
        let size = buf[27..27 + n].iter().map(|&x| x as usize).sum::<usize>();
        if n > 0 {
            *continued = buf[26 + n] == 255;
        }
        if eos && *continued {
            return Ok(None);
        }
        let total = 27 + n + size;
        v.read_at(p + 27 + n as u64, &mut buf[27 + n..total])?;
        if bos && buf[27] >= 7 && buf[27 + n..total].starts_with(b"\x80theora") {
            extension = "ogv";
        }
        let expected = le32(&buf[22..]) as u32;
        buf[22..26].fill(0);
        // Ogg CRC uses the non-reflected polynomial and starts from zero.
        let mut crc = 0u32;
        for &b in &buf[..total] {
            crc ^= (b as u32) << 24;
            for _ in 0..8 {
                crc = (crc << 1) ^ if crc >> 31 == 1 { 0x04c11db7 } else { 0 }
            }
        }
        if crc != expected {
            return Ok(None);
        }
        p += total as u64;
        if eos {
            // Keep a tombstone so a second BOS cannot reuse this serial.
            streams.insert(serial, None);
            live -= 1;
            if live == 0 {
                return Ok(Some(Extent {
                    extension: extension.into(),
                    size: p,
                    integrity: Integrity::Checksum,
                }));
            }
        }
    }
    Ok(None)
}
fn psd(v: &View<'_>) -> Probe {
    let b = read::<26>(v, 0)?;
    let channels = be16(&b[12..]);
    let height = be32(&b[14..]);
    let width = be32(&b[18..]);
    let depth = be16(&b[22..]);
    if b[6..12] != [0; 6]
        || !(1..=56).contains(&channels)
        || !(1..=30000).contains(&width)
        || !(1..=30000).contains(&height)
        || !matches!(depth, 1 | 8 | 16 | 32)
        || !matches!(be16(&b[24..]),0..=4|7..=9)
    {
        return Ok(None);
    }
    let mut p = 26;
    for _ in 0..3 {
        p += 4 + be32(&read::<4>(v, p)?)
    }
    let encoding = be16(&read::<2>(v, p)?);
    p += 2;
    let rows = height * channels;
    match encoding {
        0 => p += rows * (width * depth).div_ceil(8),
        1 => {
            let mut lengths = vec![0; rows as usize * 2];
            v.read_at(p, &mut lengths)?;
            p += rows * 2
                + lengths
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|v| be16(v))
                    .sum::<u64>();
        }
        _ => return Ok(None),
    }
    found(v, "psd", p)
}
fn qoi(v: &View<'_>) -> Probe {
    use std::io::{BufReader, Read};
    let b = read::<14>(v, 0)?;
    let w = be32(&b[4..]);
    let h = be32(&b[8..]);
    if w == 0 || h == 0 || w * h > 400_000_000 || !matches!(b[12], 3 | 4) || b[13] > 1 {
        return Ok(None);
    }
    let mut reader = BufReader::new(v.clone());
    reader.read_exact(&mut [0; 14])?;
    let mut todo = w * h;
    let mut p = 14;
    while todo > 0 {
        let mut byte = [0];
        reader.read_exact(&mut byte)?;
        let (more, n) = match byte[0] {
            254 => (3, 1),
            255 => (4, 1),
            192..=253 => (0, 1 + (byte[0] & 63) as u64),
            128..=191 => (1, 1),
            _ => (0, 1),
        };
        if n > todo {
            return Ok(None);
        }
        reader.read_exact(&mut [0; 4][..more])?;
        p += 1 + more as u64;
        todo -= n;
    }
    if read::<8>(v, p)? != [0, 0, 0, 0, 0, 0, 0, 1] {
        return Ok(None);
    }
    found(v, "qoi", p + 8)
}
