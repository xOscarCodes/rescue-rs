//! PhotoRec's specialist media, document, backup and scientific file handlers.
//! Callers provide an already matched signature at the start of a bounded view.
use crate::{Extent, Integrity, View};
use std::io;
type Probe = io::Result<Option<Extent>>;
const ESTIMATE: u64 = 16 << 20;
const RECORDS: usize = 1_048_576;
const LIMIT: u64 = (2 << 40) - 1;

macro_rules! require {
    ($condition:expr) => {
        if !$condition {
            return Ok(None);
        }
    };
}

mod documents;
mod science;
#[cfg(test)]
mod tests;
mod video;

fn read<const N: usize>(v: &View<'_>, at: u64) -> io::Result<[u8; N]> {
    let mut data = [0; N];
    v.read_at(at, &mut data)?;
    Ok(data)
}

fn le16(data: &[u8]) -> u64 {
    u16::from_le_bytes(data[..2].try_into().unwrap()).into()
}
fn le32(data: &[u8]) -> u64 {
    u32::from_le_bytes(data[..4].try_into().unwrap()).into()
}
fn be16(data: &[u8]) -> u64 {
    u16::from_be_bytes(data[..2].try_into().unwrap()).into()
}
fn be32(data: &[u8]) -> u64 {
    u32::from_be_bytes(data[..4].try_into().unwrap()).into()
}

fn extent(v: &View<'_>, key: &str, size: u64, integrity: Integrity) -> Probe {
    require!((1..=LIMIT).contains(&size));
    if size > v.len() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(Some(Extent {
        extension: key.into(),
        size,
        integrity,
    }))
}

fn found(v: &View<'_>, key: &str, size: u64) -> Probe {
    extent(v, key, size, Integrity::Structural)
}
fn estimate(v: &View<'_>, key: &str, cap: u64) -> Probe {
    extent(v, key, v.len().min(cap), Integrity::Estimated)
}

pub(crate) const DOVECOT: usize = 0x14000;

pub(crate) fn prefilter(key: &str, prefix: &[u8]) -> bool {
    key != "dovecot"
        || (prefix.get(DOVECOT..DOVECOT + 2) != Some(&[0, 0][..])
            && prefix[..prefix.len().min(DOVECOT)].iter().all(|&b| b == 0))
}

pub(crate) fn probe(key: &str, v: &View<'_>) -> Probe {
    match key {
        "bvr" | "dad" | "mlv" | "r3d" => video::records(v, key),
        "idx" => video::idx(v),
        "dv" => video::dv(v),
        "mdat" => video::mdat(v),
        "mxf" => video::mxf(v),
        "hdf" => science::hdf(v),
        "fits" => science::fits(v),
        "pdb" => science::pdb(v),
        "indd" => documents::indd(v),
        "che" => documents::che(v),
        "win" => documents::win(v),
        "pct" => documents::pct(v),
        "nk2" => documents::nk2(v),
        "crw" => documents::crw(v),
        "orf" | "rw2" => documents::raw(v, key),
        "snag" => {
            require!(read::<8>(v, 24)? == *b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1");
            let Some(ole) = crate::media::probe("doc", &v.suffix(24)?)? else {
                return Ok(None);
            };
            found(v, key, 24 + ole.size)
        }
        "fp7" => {
            require!(v.len() >= 4096 && read::<4>(v, 0x20d)? == *b"HBAM");
            let ext = if read::<6>(v, 0x21e)? == *b"Pro 12" {
                "fmp12"
            } else {
                key
            };
            estimate(v, ext, v.len().min(ESTIMATE) / 4096 * 4096)
        }
        "fh5" => {
            let n = be32(&read::<4>(v, 8)?);
            require!(n >= 12 && v.len() >= 4096);
            if n > v.len() {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            estimate(v, key, n + 4096)
        }
        "mig" => migration(v),
        "spf" | "tib" => backup(v, key),
        "vault" => vault(v),
        "dovecot" => {
            // Check the far end first. Most all-zero blocks are free space.
            require!(v.len() >= DOVECOT as u64 + 2 && read::<2>(v, DOVECOT as u64)? != [0; 2]);
            // Walk backwards to reject shifted candidates at a zero-run
            // boundary without rereading the entire run for each sector.
            let mut block = [0; 4096];
            for pos in (0..DOVECOT).step_by(block.len()).rev() {
                v.read_at(pos as u64, &mut block)?;
                require!(prefilter(key, &block));
            }
            estimate(v, key, ESTIMATE)
        }
        _ => Ok(None),
    }
}

fn migration(v: &View<'_>) -> Probe {
    let mut pos = 0x34;
    for _ in 0..RECORDS {
        let entry = read::<8>(v, pos)?;
        if &entry[..4] != b"MRTS" {
            require!(pos != 0x34);
            return found(v, "mig", pos + 8);
        }
        pos += 24 + le32(&read::<4>(v, pos + 8)?);
    }
    Ok(None)
}

fn backup(v: &View<'_>, key: &str) -> Probe {
    if key == "tib" && read::<4>(v, 0)? == [0xb4, 0x6e, 0x68, 0x44] {
        return estimate(v, key, ESTIMATE);
    }
    let end = v.len().min(LIMIT) / 512 * 512;
    let mut pos = 0;
    let mut last = 0;
    let mut buf = vec![0; 64 << 10];
    while pos < end {
        let n = (end - pos).min(buf.len() as u64) as usize;
        v.read_at(pos, &mut buf[..n])?;
        for block in buf[..n].as_chunks::<512>().0 {
            pos += 512;
            if key == "tib" {
                if block.ends_with(b"\0\0\x20\xa2\xb9\x24\xce") {
                    return found(v, key, pos);
                }
                if pos <= ESTIMATE && block.iter().any(|&x| x != 0) {
                    last = pos;
                }
            } else if block[..8] != [0; 8] && block[8..] == [0; 504] {
                return found(v, key, pos);
            }
        }
    }
    if key == "tib" && last != 0 {
        return estimate(v, key, last);
    }
    Err(io::ErrorKind::UnexpectedEof.into())
}

fn vault(v: &View<'_>) -> Probe {
    let mut buf = vec![0; 64 << 10];
    let mut pos = 18;
    while pos + 29 <= v.len().min(LIMIT) {
        let n = (v.len() - pos).min(buf.len() as u64) as usize;
        v.read_at(pos, &mut buf[..n])?;
        for i in memchr::memchr_iter(b'-', &buf[..n - 28]) {
            if buf[i + 5] == b'-' && buf[i + 10] == b'-' && buf[i + 15] == b'-' && buf[i + 28] == 0
            {
                return found(v, "vault", pos + i as u64 + 29);
            }
        }
        pos += n as u64 - 28;
    }
    Err(io::ErrorKind::UnexpectedEof.into())
}
