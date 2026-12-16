//! PhotoRec archive, executable and binary metadata probes.
//! The scanner has matched the corresponding catalog signature at offset zero
//! of this View (including any family-specific displacement).
use crate::{Extent, Integrity, View};
use std::io;

mod compression;
mod executable;
mod openpgp;
mod records;
#[cfg(test)]
mod tests;

enum Failure {
    Reject,
    Read(io::Error),
}
impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Self::Read(e)
    }
}
type Result<T> = std::result::Result<T, Failure>;

fn require(valid: bool) -> Result<()> {
    valid.then_some(()).ok_or(Failure::Reject)
}
fn within(v: &View<'_>, end: u64) -> Result<()> {
    if end > v.len() {
        return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
    }
    Ok(())
}

fn read<const N: usize>(v: &View<'_>, pos: u64) -> Result<[u8; N]> {
    let mut a = [0; N];
    v.read_at(pos, &mut a)?;
    Ok(a)
}

// Only used with fixed fields of already read, size-checked headers.
fn le16(b: &[u8]) -> u64 {
    u16::from_le_bytes(b[..2].try_into().unwrap()).into()
}
fn le32(b: &[u8]) -> u64 {
    u32::from_le_bytes(b[..4].try_into().unwrap()).into()
}
fn le64(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[..8].try_into().unwrap())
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

fn structural(key: &str, v: &View<'_>, size: u64) -> Result<Extent> {
    require(size > 0)?;
    within(v, size)?;
    Ok(Extent {
        size,
        extension: key.into(),
        integrity: Integrity::Structural,
    })
}

fn estimate(key: &str, v: &View<'_>, minimum: u64) -> Result<Extent> {
    within(v, minimum)?;
    Ok(Extent {
        size: v.len().min(minimum.max(16 << 20)),
        extension: key.into(),
        integrity: Integrity::Estimated,
    })
}

pub(crate) fn probe(key: &str, v: &View<'_>) -> io::Result<Option<Extent>> {
    match parse(key, v) {
        Ok(extent) => Ok(Some(extent)),
        Err(Failure::Reject) => Ok(None),
        Err(Failure::Read(e)) => Err(e),
    }
}

fn parse(key: &str, v: &View<'_>) -> Result<Extent> {
    const MAX_PHOTOREC_SIZE: u64 = (1 << 41) - 1;
    let size = match key {
        "ace" => ace(v)?,
        "axx" => axx(v)?,
        "bac" => bac(v)?,
        "bfa" => {
            let h = read::<35>(v, 0)?;
            let n = le64(&h[8..]);
            require(n <= MAX_PHOTOREC_SIZE)?;
            // Blowfish Advanced CS stores a minimum, before cipher padding.
            return estimate(key, v, le16(&h[4..]) + n);
        }
        "bz2" => compression::bzip(v)?,
        "class" => records::class(v)?,
        "exe" => return executable::probe(v),
        "gpg" => return openpgp::probe(v),
        "jks" => records::jks(v)?,
        "lzh" => compression::lha(v)?,
        "lz" => return compression::lzip(v),
        "lzo" => compression::lzop(v)?,
        "rpm" => return rpm(v),
        "torrent" => records::torrent(v)?,
        "xar" => {
            let h = read::<28>(v, 0)?;
            let header = be16(&h[4..]);
            let toc = be64(&h[8..]);
            let alg = be32(&h[24..]);
            require(be16(&h[6..]) == 1 && header >= 28 && alg <= 4 && toc < MAX_PHOTOREC_SIZE)?;
            require(alg != 3 || (header >= 32 && header.is_multiple_of(4)))?;
            return estimate(key, v, header + toc);
        }
        "jsonlz4" => records::moz_lz4(v)?,
        "plist" => return records::plist(v),
        "prc" => {
            require(read::<4>(v, 68)? == [0; 4])?;
            return estimate(key, v, 72);
        }
        "pyc" => {
            // Code object, with zero module arguments. Python 3.3 added
            // source size to the header and 3.4 added the marshal REF flag.
            let magic = le16(&read::<2>(v, 0)?);
            let offset = if matches!(magic, 3230 | 3310) && read::<4>(v, 8)? != *b"c\0\0\0" {
                12
            } else {
                8
            };
            let tag = read::<4>(v, offset)?;
            require(tag[0] & 0x7f == b'c' && tag[1..] == [0; 3])?;
            return estimate(key, v, offset + 4);
        }
        _ => return Err(Failure::Reject),
    };
    structural(key, v, size)
}

fn ace(v: &View<'_>) -> Result<u64> {
    let mut pos = 0;
    let mut header_bytes = 0;
    for index in 0..=65536 {
        if v.len() - pos < 7 {
            break;
        }
        let h = read::<7>(v, pos)?;
        let n = le16(&h[2..]);
        if n < 3 || !matches!(h[4], 0 | 1 | 2 | 5) || (pos != 0 && h[4] == 0) {
            break;
        }
        require(index < 65536)?;
        require(pos != 0 || (h[4] == 0 && n >= 26))?;
        header_bytes += n;
        require(header_bytes <= 64 << 20)?;
        let mut body = vec![0; n as usize];
        v.read_at(pos + 4, &mut body)?;
        // ACE stores the low half of the uncomplemented CRC accumulator.
        require((!crc32fast::hash(&body) as u16) as u64 == le16(&h))?;
        pos += 4 + n;
        if h[5] & 1 != 0 {
            require(n >= 7)?;
            pos += le32(&body[3..]);
            within(v, pos)?;
        }
    }
    require(pos >= 30)?;
    Ok(pos)
}

fn axx(v: &View<'_>) -> Result<u64> {
    let mut pos = 0x25;
    for _ in 0..65536 {
        let h = read::<5>(v, pos)?;
        let len = le32(&h);
        require(len >= 5)?;
        if h[4] == 63 {
            require(len == 13)?;
            let size = le64(&read::<8>(v, pos + 5)?);
            require(size < 1 << 63)?;
            return Ok(pos + len + size);
        }
        pos += len;
    }
    Err(Failure::Reject)
}

fn bac(v: &View<'_>) -> Result<u64> {
    let mut pos = 0;
    for _ in 0..1_000_000 {
        if pos != 0 && v.len() - pos < 24 {
            return Ok(pos);
        }
        let h = read::<24>(v, pos)?;
        let size = be32(&h[4..]);
        if &h[12..16] != b"BB02" || size < 24 || (pos != 0 && be32(&h[8..]) == 0) {
            return Ok(pos);
        }
        pos += size;
        within(v, pos)?;
    }
    Err(Failure::Reject)
}

// RPM v3 signature header tags RPMSIGTAG_SIZE and RPMSIGTAG_LONGSIZE
// store the number of bytes following the aligned signature header.
fn rpm(v: &View<'_>) -> Result<Extent> {
    let lead = read::<96>(v, 0)?;
    let sig = be16(&lead[78..]);
    require(be16(&lead[6..]) <= 1 && lead[10] != 0 && matches!(sig, 0 | 1 | 5))?;
    if sig != 5 {
        return estimate("rpm", v, 128);
    }
    let head = read::<16>(v, 96)?;
    require(head[..4] == [0x8e, 0xad, 0xe8, 1])?;
    let entries = be32(&head[8..]);
    require(entries <= 65536)?;
    let store = 112 + entries * 16;
    let len = be32(&head[12..]);
    let start = (store + len).next_multiple_of(8);
    let content = read::<16>(v, start)?;
    require(content[..4] == head[..4])?;
    let min = 16 + 16 * be32(&content[8..]) + be32(&content[12..]);
    let mut size = None;
    for i in 0..entries {
        let rec = read::<16>(v, 112 + 16 * i)?;
        let offset = be32(&rec[8..]);
        match (be32(&rec), be32(&rec[4..]), be32(&rec[12..])) {
            (1000, 4, 1) if offset + 4 <= len => size = Some(be32(&read::<4>(v, store + offset)?)),
            (270, 5, 1) if offset + 8 <= len => {
                size = Some(be64(&read::<8>(v, store + offset)?));
                break;
            }
            _ => {}
        }
    }
    match size {
        Some(n) => {
            require(n >= min && n <= ((1 << 41) - 1))?;
            structural("rpm", v, start + n)
        }
        None => estimate("rpm", v, start + min),
    }
}
