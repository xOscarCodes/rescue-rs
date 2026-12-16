//! Bounded contiguous-file probes. The scanner has already matched the signature.
//! Reject impossible structures, while retaining UnexpectedEof for partial recovery.
use crate::{Extent, Integrity, Signature, View};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};

type Probe = io::Result<Option<Extent>>;
const MAX_RECORDS: usize = 1_000_000;

macro_rules! require {
    ($test:expr) => {
        if !$test {
            return Ok(None);
        }
    };
}

mod archives;
pub(crate) use archives::tar_record;
mod images;
mod media;
mod pdf;
#[cfg(test)]
mod tests;

pub(crate) fn signatures() -> Vec<Signature> {
    let patterns: &[(&str, usize, &[u8])] = &[
        ("jpg", 0, b"\xff\xd8\xff"),
        ("png", 0, b"\x89PNG\r\n\x1a\n"),
        ("gif", 0, b"GIF87a"),
        ("gif", 0, b"GIF89a"),
        ("zip", 0, b"PK\x03\x04"),
        ("pdf", 0, b"%PDF-"),
        ("riff", 0, b"RIFF"),
        ("mp4", 4, b"ftyp"),
        ("bmp", 0, b"BM"),
        ("sqlite", 0, b"SQLite format 3\0"),
        ("7z", 0, b"7z\xbc\xaf\x27\x1c"),
        ("tar", 257, b"ustar"),
        ("gz", 0, b"\x1f\x8b\x08"),
    ];
    patterns
        .iter()
        .map(|&(key, offset, magic)| Signature {
            key: key.into(),
            offset,
            magic: magic.to_vec(),
            structured: true,
        })
        .collect()
}

pub(crate) fn probe(key: &str, v: &View<'_>) -> Probe {
    match key {
        "jpg" => images::jpeg(v),
        "png" => images::png(v),
        "gif" => images::gif(v),
        "zip" => archives::zip(v),
        "pdf" => pdf::pdf(v),
        "riff" => media::riff(v),
        "mp4" => media::mp4(v),
        "bmp" => images::bmp(v),
        "sqlite" => sqlite(v),
        "7z" => archives::seven_zip(v),
        "tar" => archives::tar(v),
        "gz" => archives::gzip(v),
        _ => Ok(None),
    }
}

fn truncated<T>() -> io::Result<T> {
    Err(io::ErrorKind::UnexpectedEof.into())
}

fn complete(v: &View<'_>, size: u64, extension: &str, integrity: Integrity) -> Probe {
    if size > v.len() {
        return truncated();
    }
    Ok(Some(Extent {
        size,
        extension: extension.into(),
        integrity,
    }))
}

fn read<const N: usize>(v: &View<'_>, pos: u64) -> io::Result<[u8; N]> {
    let mut b = [0; N];
    v.read_at(pos, &mut b)?;
    Ok(b)
}

fn take<const N: usize>(r: &mut impl Read) -> io::Result<[u8; N]> {
    let mut b = [0; N];
    r.read_exact(&mut b)?;
    Ok(b)
}

fn le16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}
fn be16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}
fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes(b[..4].try_into().unwrap())
}
fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes(b[..4].try_into().unwrap())
}

fn update_crc(
    v: &View<'_>,
    mut pos: u64,
    mut len: u64,
    crc: &mut crc32fast::Hasher,
) -> io::Result<()> {
    if pos > v.len() || len > v.len() - pos {
        return truncated();
    }
    let mut buf = [0; 16384];
    while len > 0 {
        let n = len.min(buf.len() as u64) as usize;
        v.read_at(pos, &mut buf[..n])?;
        crc.update(&buf[..n]);
        pos += n as u64;
        len -= n as u64;
    }
    Ok(())
}

fn sqlite(v: &View<'_>) -> Probe {
    let h = read::<101>(v, 0)?;
    let page = match be16(&h[16..]) {
        1 => 65536u64,
        n if n >= 512 && n.is_power_of_two() => u64::from(n),
        _ => return Ok(None),
    };
    let count = u64::from(be32(&h[28..]));
    // The SQLite file format only defines the database length when these
    // counters match. A stale count could swallow unrelated files.
    require!(count > 0 && h[24..28] == h[92..96]);
    require!((1..=2).contains(&h[18]) && (1..=2).contains(&h[19]));
    require!(page - u64::from(h[20]) >= 480 && h[21..24] == [64, 32, 32]);
    require!(matches!(h[100], 5 | 13));
    complete(v, page * count, "sqlite", Integrity::Structural)
}
