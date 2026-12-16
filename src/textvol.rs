//! PhotoRec's text family and several formats with short magic strings.
//! A weak signature only selects a parser. Check the bytes again inside
//! the bounded View, even when an in-memory scanner prefilter ran.
use crate::{Extent, Integrity, View};
use std::io;

#[cfg(test)]
mod tests;
mod text;
pub(crate) fn upstream_text_extension(magic: &[u8]) -> Option<&'static str> {
    text::upstream_text_extension(magic)
}
mod xml;

type Probe = io::Result<Option<Extent>>;
const ESTIMATE_LIMIT: u64 = 16 << 20;

fn result(v: &View<'_>, ext: &str, size: u64, integrity: Integrity) -> Probe {
    if size > v.len() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok((size > 0).then(|| Extent {
        extension: ext.into(),
        size,
        integrity,
    }))
}

fn le16(b: &[u8], at: usize) -> u64 {
    u16::from_le_bytes(b[at..at + 2].try_into().unwrap()).into()
}

fn le32(b: &[u8], at: usize) -> u64 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap()).into()
}

fn dbf_header(b: &[u8]) -> bool {
    b[0] == 3
        && matches!(b[1], 0..=19 | 81..=199)
        && (1..=12).contains(&b[2])
        && (1..=31).contains(&b[3])
        && b[12..28] == [0; 16]
        && b[30..32] == [0; 2]
        && le16(b, 8) >= 65
        && le16(b, 8) % 32 == 1
        && le16(b, 10) >= 2
}

fn dbf(v: &View<'_>, b: &[u8]) -> Probe {
    if b.len() < 32 || !dbf_header(b) {
        return Ok(None);
    }
    // dBASE III. Years are offsets from 1900, including modern dates.
    let header = le16(b, 8);
    let record = le16(b, 10);
    let count = le32(b, 4);
    if header > v.len() {
        return Ok(None);
    }
    let mut fields = vec![0; header as usize - 32];
    v.read_at(32, &mut fields)?;
    if fields.last() != Some(&0x0d) {
        return Ok(None);
    }
    let mut width = 1; // deletion flag
    for field in fields.as_chunks::<32>().0 {
        if field[0] == 0
            || !matches!(field[11], b'C' | b'D' | b'F' | b'L' | b'M' | b'N')
            || field[16] == 0
        {
            return Ok(None);
        }
        width += u64::from(field[16]);
    }
    if width != record {
        return Ok(None);
    }
    let size = header + count * record;
    let mut byte = [0];
    if count != 0 {
        for at in [header, size - record] {
            v.read_at(at, &mut byte)?;
            if !matches!(byte[0], b' ' | b'*') {
                return Ok(None);
            }
        }
    }
    let eof = if size < v.len() {
        v.read_at(size, &mut byte)?;
        u64::from(byte[0] == 0x1a)
    } else {
        0
    };
    result(v, "dbf", size + eof, Integrity::Structural)
}

fn marker(b: &[u8]) -> bool {
    let first = u32::from_be_bytes(b[8..12].try_into().unwrap());
    let second = u32::from_be_bytes(b[12..16].try_into().unwrap());
    b.starts_with(&[0, 0]) && first ^ second == 0x3c81_b7f5
}

fn ecryptfs(v: &View<'_>, b: &[u8]) -> Probe {
    if b.len() < 23 || !marker(b) {
        return Ok(None);
    }
    let plain = u64::from_be_bytes(b[..8].try_into().unwrap());
    if plain < 23 {
        return Ok(None);
    }
    if plain > v.len() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if b[16] != 0 && b.len() >= 26 && b[19] & 2 != 0 {
        // eCryptfs v1+ stores metadata size in extents. Round up the final
        // encrypted data extent separately from the header.
        let extent = u32::from_be_bytes(b[20..24].try_into().unwrap()) as u64;
        let count = u16::from_be_bytes([b[24], b[25]]) as u64;
        if extent.is_power_of_two()
            && (512..=65536).contains(&extent)
            && (8192..=1 << 20).contains(&(extent * count))
        {
            return result(
                v,
                "ecryptfs",
                (plain.div_ceil(extent) + count) * extent,
                Integrity::Structural,
            );
        }
    }
    result(
        v,
        "ecryptfs",
        v.len().min(plain + (1 << 20)),
        Integrity::Estimated,
    )
}

fn ext(v: &View<'_>) -> Probe {
    if v.len() < 2048 {
        return Ok(None);
    }
    let mut b = [0; 1024];
    v.read_at(1024, &mut b)?;
    let log = le32(&b, 24);
    let mut blocks = le32(&b, 4);
    let mut free = le32(&b, 12);
    if le32(&b, 96) & 0x80 != 0 {
        blocks |= le32(&b, 336) << 32;
        free |= le32(&b, 344) << 32;
    }
    if le16(&b, 56) != 0xef53
        || le16(&b, 90) != 0
        || log > 6
        || blocks < 2
        || free > blocks
        || le32(&b, 32) == 0
        || le32(&b, 16) > le32(&b, 0)
        || le16(&b, 58) & !3 != 0
        || le16(&b, 60) > 3
    {
        return Ok(None);
    }
    let Some(size) = blocks.checked_mul(1024 << log) else {
        return Ok(None);
    };
    result(v, "ext2", size, Integrity::Structural)
}

fn fat(v: &View<'_>, b: &[u8]) -> Probe {
    if b.len() < 512 {
        return Ok(None);
    }
    let sector = le16(b, 11);
    let cluster = u64::from(b[13]);
    let reserved = le16(b, 14);
    let copies = u64::from(b[16]);
    if b[510..] != [0x55, 0xaa]
        || !(b[0] == 0xe9 || b[0] == 0xeb && b[2] == 0x90)
        || !matches!(sector, 512 | 1024 | 2048 | 4096)
        || !cluster.is_power_of_two()
        || reserved == 0
        || !matches!(copies, 1 | 2)
        || !matches!(b[21], 0xf0 | 0xf8..=0xff)
    {
        return Ok(None);
    }
    let entries = le16(b, 17);
    let small = le16(b, 19);
    let length = le16(b, 22);
    let sectors = if small == 0 { le32(b, 32) } else { small };
    let table = if length == 0 { le32(b, 36) } else { length };
    let first = reserved + copies * table + (entries * 32).div_ceil(sector);
    let clusters = sectors.saturating_sub(first) / cluster;
    let bits = match clusters {
        1..4085 if (1..=256).contains(&length) => 12,
        4085..65525 if length != 0 => 16,
        65525..=0x0ffffff5
            if small == 0
                && length == 0
                && entries == 0
                && (2..clusters + 2).contains(&le32(b, 44)) =>
        {
            32
        }
        _ => return Ok(None),
    };
    if bits != 32 && (entries == 0 || !entries.is_multiple_of(16))
        || (clusters + 2) * bits > table * sector * 8
    {
        return Ok(None);
    }
    result(v, "fat", sectors * sector, Integrity::Structural)
}

const FRAME: usize = 33;

fn gsm_header(b: &[u8]) -> bool {
    b.as_chunks::<FRAME>()
        .0
        .iter()
        .all(|frame| frame[0] >> 4 == 0xd)
        && (b.len() < FRAME * 3 || b.iter().any(|&x| x != b[0]))
}

fn gsm(v: &View<'_>, b: &[u8]) -> Probe {
    if b.len() < FRAME * 3 || !gsm_header(b) {
        return Ok(None);
    }
    let mut pos = (b.len() / FRAME * FRAME) as u64;
    let mut buf = [0; FRAME * 512];
    while v.len() - pos >= FRAME as u64 {
        let len = (v.len() - pos).min(buf.len() as u64) as usize / FRAME * FRAME;
        v.read_at(pos, &mut buf[..len])?;
        let valid = buf[..len]
            .as_chunks::<FRAME>()
            .0
            .iter()
            .take_while(|f| f[0] >> 4 == 0xd)
            .count()
            * FRAME;
        pos += valid as u64;
        if valid != len {
            break;
        }
    }
    result(v, "gsm", pos, Integrity::Structural)
}

/// Reject obvious non-matches in memory. Incomplete prefixes are possible
/// at chunk boundaries and must not exclude a later successful probe.
pub(crate) fn prefilter(key: &str, prefix: &[u8]) -> bool {
    let b = &prefix[..prefix.len().min(512)];
    match key {
        "txt" => text::prefilter(b),
        "gsm" if b.len() == 512 => gsm_header(b),
        "dbf" if b.len() >= 32 => dbf_header(b),
        "ecryptfs" if b.len() >= 16 => marker(b),
        "fat" if !b.is_empty() => matches!(b[0], 0xe9 | 0xeb),
        _ => true,
    }
}

pub(crate) fn probe(key: &str, v: &View<'_>) -> Probe {
    match key {
        "ext2" => return ext(v),
        "txt" | "fasttxt" | "snz" => return text::probe(key, v),
        "xml" => return xml::symantec(v),
        _ => {}
    }
    let mut buf = [0; 512];
    let b = &mut buf[..v.len().min(512) as usize];
    v.read_at(0, b)?;
    match key {
        "fat" => fat(v, b),
        "dbf" => dbf(v, b),
        "ecryptfs" => ecryptfs(v, b),
        "gsm" => gsm(v, b),
        _ => Ok(None),
    }
}
