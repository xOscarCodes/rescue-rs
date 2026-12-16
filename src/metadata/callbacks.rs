//! PhotoRec header metadata. Only select a clock or name after checking its
//! own format, independent of the filename and requested carving families.
use super::*;
mod clocks;
mod names;
mod pe;

pub(super) fn read(v: &View<'_>, h: &[u8], out: &mut Metadata) -> io::Result<()> {
    let limit = if h.starts_with(b"MZ")
        || h.starts_with(b"PAR2\0PKT")
        || h.starts_with(b"SIMPLE  =")
        || h.starts_with(b"BEGIN:VCAL")
        || h.starts_with(b"\x30\x26\xb2\x75")
        || h.get(1..12) == Some(b"\0\0\0relogic\x02")
    {
        65536
    } else {
        4096
    };
    let b = bytes(v, 0, v.len().min(limit) as usize)?;
    if let Some((label, time)) = clocks::read(&b, v.len()) {
        out.time(label, time);
    }
    if let Some((at, length, rva)) = pe::resources(&b, v.len()) {
        let section = bytes(v, at, length)?;
        if let Some((label, stem)) = pe::version(&section, rva) {
            out.name(label, &stem);
        }
    } else if !b.starts_with(b"MZ") {
        names::read(&b, v.len(), out);
    }
    Ok(())
}

fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*b.get(at..)?.first_chunk()?))
}
fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*b.get(at..)?.first_chunk()?))
}
fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*b.get(at..)?.first_chunk()?))
}
fn le64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(*b.get(at..)?.first_chunk()?))
}

fn fat_dir(b: &[u8]) -> bool {
    b.len() >= 64
        && b.starts_with(b".          ")
        && b[32..].starts_with(b"..         ")
        && b[11] & 0x18 == 0x10
        && b[43] & 0x18 == 0x10
}
