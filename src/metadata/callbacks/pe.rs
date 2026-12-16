//! Read only the first numeric RT_VERSION name, language and translation.
//! No RVA is interpreted as a physical offset outside the resource section.
use super::*;

pub(super) fn header(b: &[u8]) -> Option<&[u8]> {
    if !b.starts_with(b"MZ") {
        return None;
    }
    let offset = le32(b, 60)? as usize;
    let pe = b.get(offset..)?;
    if offset < 64
        || !pe.starts_with(b"PE\0\0")
        || le16(pe, 22)? & 0x2002 == 0
        || !(1..=96).contains(&le16(pe, 6)?)
    {
        return None;
    }
    Some(pe)
}

pub(super) fn resources(b: &[u8], size: u64) -> Option<(u64, usize, u32)> {
    let pe = header(b)?;
    let start = 24 + usize::from(le16(pe, 20)?);
    let table = pe.get(start..start + 40 * usize::from(le16(pe, 6)?))?;
    let section = table
        .as_chunks::<40>()
        .0
        .iter()
        .find(|s| s.starts_with(b".rsrc\0\0\0"))?;
    let at = u64::from(le32(section, 20)?);
    let length = u64::from(le32(section, 16)?);
    if at < (b.len() - pe.len() + start + table.len()) as u64
        || at + length > size
        || length > 1 << 20
    {
        return None;
    }
    Some((at, length as usize, le32(section, 12)?))
}

fn version_resource(data: &[u8], rva: u32) -> Option<&[u8]> {
    let mut dir = data;
    for level in 0..3 {
        let start = 16 + 8 * usize::from(le16(dir, 12)?);
        let ids = dir.get(start..start + 8 * usize::from(le16(dir, 14)?))?;
        let entry = ids
            .as_chunks::<8>()
            .0
            .iter()
            .find(|e| level != 0 || e[..4] == 16u32.to_le_bytes())?;
        let link = le32(entry, 4)?;
        if (link >> 31 == 1) != (level < 2) {
            return None;
        }
        dir = data.get((link & 0x7fff_ffff) as usize..)?;
    }
    let offset = le32(dir, 0)?.checked_sub(rva)? as usize;
    data.get(offset..)?.get(..le32(dir, 4)? as usize)
}

// wValueLength counts bytes in the root and UTF-16 units in strings.
// Lengths exclude trailing padding that aligns the next sibling.
struct Block<'a> {
    key: String,
    kind: u16,
    value: &'a [u8],
    children: &'a [u8],
    rest: &'a [u8],
}

fn block(b: &[u8]) -> Option<Block<'_>> {
    let len = usize::from(le16(b, 0)?);
    let data = b.get(..len)?;
    let kind = le16(data, 4)?;
    if kind > 1 {
        return None;
    }
    let key_len = data
        .get(6..)?
        .as_chunks::<2>()
        .0
        .iter()
        .take(128)
        .position(|x| *x == [0; 2])?;
    let key = names::utf16(&data[6..6 + key_len * 2])?;
    let start = (8 + key_len * 2).next_multiple_of(4);
    let end = start + usize::from(le16(data, 2)?) * (1 + usize::from(kind));
    Some(Block {
        key,
        kind,
        value: data.get(start..end)?,
        children: data.get(end.next_multiple_of(4)..).unwrap_or_default(),
        rest: b.get(len.next_multiple_of(4)..).unwrap_or_default(),
    })
}

pub(super) fn version(data: &[u8], rva: u32) -> Option<(&'static str, String)> {
    let root = block(version_resource(data, rva)?)?;
    if root.key != "VS_VERSION_INFO"
        || root.kind != 0
        || (!root.value.is_empty()
            && (root.value.len() != 52 || !root.value.starts_with(b"\xbd\x04\xef\xfe")))
    {
        return None;
    }
    let info = block(root.children)?;
    if info.key != "StringFileInfo" || info.kind != 1 || !info.value.is_empty() {
        return None;
    }
    let table = block(info.children)?;
    if table.key.len() != 8
        || !table.key.bytes().all(|c| c.is_ascii_hexdigit())
        || table.kind != 1
        || !table.value.is_empty()
    {
        return None;
    }
    let mut fields = table.children;
    let mut fallback = None;
    while !fields.is_empty() {
        let item = block(fields)?;
        fields = item.rest;
        if item.kind != 1 || !matches!(item.key.as_str(), "OriginalFilename" | "InternalName") {
            continue;
        }
        let v = item.value.strip_suffix(&[0, 0])?;
        if v.as_chunks::<2>().0.contains(&[0, 0]) || v.is_empty() {
            continue;
        }
        let text = names::utf16(v)?;
        if item.key == "OriginalFilename" {
            let stem = text.rsplit_once('.').map_or(text.as_str(), |x| x.0);
            return Some(("PE OriginalFilename", stem.to_string()));
        }
        fallback = Some(("PE InternalName", text));
    }
    fallback
}
