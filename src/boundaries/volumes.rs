//! Structural ends for a subset of extended-catalog estimates.
use crate::View;
use std::io;

mod sparse;
#[cfg(test)]
mod tests;

type End = io::Result<Option<u64>>;

pub(super) fn boundary(key: &str, v: &View<'_>) -> End {
    let end = match key {
        "reg" => registry(v)?,
        "ibd" => innodb(v)?,
        "myi" => myisam(v)?,
        "sparseimage" => filevault(v)?,
        "vmdk" => sparse::vmware(v)?,
        "hds" => sparse::parallels(v)?,
        "cow" => sparse::qcow(v)?,
        "xfs" => xfs_agf(v)?,
        _ => None,
    };
    Ok(end.filter(|&n| n <= v.len()))
}

fn read<const N: usize>(v: &View<'_>, at: u64) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    v.read_at(at, &mut bytes)?;
    Ok(bytes)
}

// Offsets below are constants in fixed-size records.
fn le32(b: &[u8], i: usize) -> u64 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as u64
}
fn le64(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}
fn be32(b: &[u8], i: usize) -> u64 {
    u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as u64
}
fn be64(b: &[u8], i: usize) -> u64 {
    u64::from_be_bytes(b[i..i + 8].try_into().unwrap())
}

fn registry(v: &View<'_>) -> End {
    let h = read::<512>(v, 0)?;
    if h.starts_with(b"CREG") {
        return registry_9x(v, &h);
    }
    // Only primary hives with matching sequence numbers. Log files have
    // the same signature but their payload is not a sequence of hive bins.
    let bins = le32(&h, 40);
    let root = le32(&h, 36);
    if !h.starts_with(b"regf")
        || le32(&h, 4) != le32(&h, 8)
        || le32(&h, 20) != 1
        || le32(&h, 28) != 0
        || le32(&h, 32) != 1
        || !bins.is_multiple_of(4096)
        || 4096 + bins > v.len()
        || root >= bins
        || !root.is_multiple_of(8)
    {
        return Ok(None);
    }
    let xor = h[..508]
        .as_chunks::<4>()
        .0
        .iter()
        .fold(0, |acc, x| acc ^ u32::from_le_bytes(*x));
    if le32(&h, 508) != xor.clamp(1, u32::MAX - 1) as u64 {
        return Ok(None);
    }
    let mut pos = 0;
    for _ in 0..65536 {
        let bin = read::<12>(v, 4096 + pos)?;
        let size = le32(&bin, 8);
        if !bin.starts_with(b"hbin")
            || le32(&bin, 4) != pos
            || size == 0
            || !size.is_multiple_of(4096)
            || pos + size > bins
        {
            return Ok(None);
        }
        if (pos..pos + size).contains(&root) {
            if root < pos + 32 || root + 80 > pos + size {
                return Ok(None);
            }
            let cell = read::<6>(v, 4096 + root)?;
            let length = i32::from_le_bytes(cell[..4].try_into().unwrap());
            if length > -80
                || length % 8 != 0
                || root + length.unsigned_abs() as u64 > pos + size
                || &cell[4..] != b"nk"
            {
                return Ok(None);
            }
        }
        pos += size;
        if pos == bins {
            return Ok(Some(4096 + bins));
        }
    }
    Ok(None)
}

fn registry_9x(v: &View<'_>, h: &[u8]) -> End {
    let mut pos = le32(h, 8);
    let count = u16::from_le_bytes([h[16], h[17]]);
    if pos < 32 || count == 0 || h[6..8] != [1, 0] {
        return Ok(None);
    }
    for index in 0..count {
        let bin = read::<32>(v, pos)?;
        let size = le32(&bin, 4);
        if !bin.starts_with(b"RGDB")
            || bin[14..16] != index.to_le_bytes()
            || size < 32
            || !size.is_multiple_of(4)
            || le32(&bin, 8) > size - 32
        {
            return Ok(None);
        }
        pos += size;
    }
    Ok((pos >= 4096).then_some(pos))
}

fn innodb(v: &View<'_>) -> End {
    // This catalog signature locates the compact index records in page 3
    // of an uncompressed 16 KiB tablespace. FSP_SIZE is in physical pages.
    const PAGE: u64 = 16384;
    let h = read::<58>(v, 0)?;
    let space = be32(&h, 38);
    let pages = be32(&h, 46);
    let flags = be32(&h, 54);
    if be32(&h, 4) != 0
        || h[24..26] != [0, 8]
        || space == 0
        || space != be32(&h, 34)
        // Legacy Antelope and Barracuda or MariaDB full_crc32 (16 KiB).
        || !matches!(flags, 0 | 0x21 | 0x15)
        || pages < 4
        || pages * PAGE > v.len()
    {
        return Ok(None);
    }
    // The low half of the page LSN repeats in its trailer. full_crc32
    // swaps the two trailer words compared with the traditional layout.
    let trailer = if flags == 0x15 { 8 } else { 4 };
    for (page, kind) in [(0, 8u16), (1, 5), (2, 3), (3, 0x45bf)] {
        let header = read::<38>(v, page * PAGE)?;
        if be32(&header, 4) != page
            || be32(&header, 34) != space
            || header[24..26] != kind.to_be_bytes()
            || header[20..24] != read::<4>(v, (page + 1) * PAGE - trailer)?
        {
            return Ok(None);
        }
    }
    Ok(Some(pages * PAGE))
}

fn myisam(v: &View<'_>) -> End {
    let h = read::<68>(v, 0)?;
    if h.starts_with(b"\xfe\x01") {
        return form(v, &h);
    }
    if !h.starts_with(b"\xfe\xfe\x07\x01") {
        return Ok(None);
    }
    let word = |i: usize| u16::from_be_bytes([h[i], h[i + 1]]) as u64;
    let header = word(6);
    let base = word(12);
    let end = be64(&h, 60);
    // MI_STATE_INFO followed by per-key, key-block and key-part records.
    // A dirty or crashed table can retain an obsolete length.
    if word(8) != 176
        || word(10) != 100
        || base != 176 + 8 * (h[18] as u64 + h[21] as u64) + 4 * word(14)
        || base + 100 > header
        || word(24) != 0
        || h[26] & 6 != 0
        || end < header
        || !end.is_multiple_of(1024)
    {
        return Ok(None);
    }
    let first = u64::from_be_bytes(read(v, base)?);
    Ok((first >= header && first <= end && first.is_multiple_of(1024)).then_some(end))
}

// MariaDB single-form files carry matching actual and reserved sizes.
// Older MySQL FRM writers can reserve more than they actually write.
fn form(v: &View<'_>, h: &[u8]) -> End {
    let word = |i: usize| u16::from_le_bytes([h[i], h[i + 1]]) as u64;
    let keys = word(6);
    let end = le32(h, 10);
    if !(7..=10).contains(&h[2])
        || h[3] != 9
        || word(8) != 1
        || keys != 68 + word(4)
        || word(14) < word(28)
        || word(14) == 65535
        || end > v.len()
    {
        return Ok(None);
    }
    let data = u32::from_le_bytes(read(v, keys - 4)?) as u64;
    if data != keys + word(14) + word(16) + le32(h, 55) || data + 288 > end {
        return Ok(None);
    }
    let sizes = read::<4>(v, data)?;
    let size = u16::from_le_bytes([sizes[0], sizes[1]]) as u64;
    Ok((sizes[..2] == sizes[2..] && data + size == end).then_some(end))
}

fn filevault(v: &View<'_>) -> End {
    // Version 2 encrypted disk image. Require whole encryption blocks,
    // avoiding any inference about how a partial final block was padded.
    let h = read::<72>(v, 0)?;
    let block = be32(&h, 52);
    let size = be64(&h, 56);
    let offset = be64(&h, 64);
    if !h.starts_with(b"encrcdsa")
        || be32(&h, 8) != 2
        || block != 4096
        || offset < block
        || !offset.is_multiple_of(block)
        || size == 0
        || !size.is_multiple_of(block)
    {
        return Ok(None);
    }
    Ok(offset.checked_add(size))
}

// XFS places AGF and AGI in consecutive filesystem sectors. Validate
// their allocation group identity and the basic tree root addresses.
fn xfs_agf(v: &View<'_>) -> End {
    let agf = read::<24>(v, 0)?;
    let length = be32(&agf, 12);
    let root = |n| (1..length).contains(&n);
    if !agf.starts_with(b"XAGF\0\0\0\x01")
        || !root(be32(&agf, 16))
        || !root(be32(&agf, 20))
        || be32(&agf, 16) == be32(&agf, 20)
    {
        return Ok(None);
    }
    let mut found = None;
    for sector in [512, 1024, 2048, 4096, 8192, 16384, 32768] {
        if sector + 24 > v.len() {
            break;
        }
        let agi = read::<24>(v, sector)?;
        if agi.starts_with(b"XAGI") && agi[4..16] == agf[4..16] && root(be32(&agi, 20)) {
            if found.is_some() {
                return Ok(None);
            }
            found = Some(sector);
        }
    }
    Ok(found)
}
