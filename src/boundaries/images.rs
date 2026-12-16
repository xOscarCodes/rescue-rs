//! Optional ends for image families whose initial probe yields an estimate.
//! Each reader checks its own variant, with offsets relative to the candidate.
use crate::View;
use std::io;

type End = io::Result<Option<u64>>;

macro_rules! require {
    ($condition:expr) => {
        if !$condition {
            return Ok(None);
        }
    };
}

fn read<const N: usize>(v: &View<'_>, at: u64) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    v.read_at(at, &mut bytes)?;
    Ok(bytes)
}

fn be16(b: &[u8]) -> u64 {
    u16::from_be_bytes(b[..2].try_into().unwrap()).into()
}
fn be32(b: &[u8]) -> u64 {
    u32::from_be_bytes(b[..4].try_into().unwrap()).into()
}
fn le16(b: &[u8]) -> u64 {
    u16::from_le_bytes(b[..2].try_into().unwrap()).into()
}
fn le32(b: &[u8]) -> u64 {
    u32::from_le_bytes(b[..4].try_into().unwrap()).into()
}
fn le64(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[..8].try_into().unwrap())
}

mod camera;
mod directories;
mod packed;
mod pict;
mod xcf;

pub(super) fn boundary(key: &str, v: &View<'_>) -> io::Result<Option<u64>> {
    let result = match key {
        "rdc" | "qkt" | "xv" => packed::end(key, v),
        "x3f" => directories::x3f(v),
        "nd2" => directories::nd2(v),
        "xcf" => xcf::file(v),
        "pct" => pict::file(v),
        "r3d" => camera::red(v),
        "orf" | "rw2" => camera::raw(v, key),
        _ => Ok(None),
    };
    match result {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
        other => other,
    }
}

#[cfg(test)]
mod tests;
