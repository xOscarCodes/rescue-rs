//! Use only supported layouts whose allocation metadata accounts for the
//! entire referenced payload. Virtual capacity never supplies a file size.
use super::{End, View, be32, be64, le32, le64, read};
use std::io;

const SECTOR: u64 = 512;
const MAX_BLOCKS: u64 = 1 << 20;

// Require a packed series of physical blocks following the metadata,
// regardless of their order in the logical address space.
fn packed(mut blocks: Vec<u64>, start: u64, stride: u64) -> Option<u64> {
    blocks.sort_unstable();
    let mut next = start;
    for sector in blocks {
        if sector != next {
            return None;
        }
        next = next.checked_add(stride)?;
    }
    next.checked_mul(SECTOR)
}

fn bytes(v: &View<'_>, at: u64, count: u64) -> io::Result<Vec<u8>> {
    let mut buf = vec![0; count as usize];
    v.read_at(at, &mut buf)?;
    Ok(buf)
}

pub(super) fn parallels(v: &View<'_>) -> End {
    let h = read::<64>(v, 0)?;
    let stride = le32(&h, 28);
    let count = le32(&h, 32);
    let minimum = (64 + count * 4).div_ceil(SECTOR);
    let start = match le32(&h, 48) {
        0 => minimum,
        other => other,
    };
    // Old WithoutFreeSpace uses absolute sectors in the BAT. A zero
    // data offset implies the next sector boundary after that table.
    if !h.starts_with(b"WithoutFreeSpace")
        || le32(&h, 16) != 2
        || !stride.is_power_of_two()
        || count == 0
        || count > MAX_BLOCKS
        || le64(&h, 36).div_ceil(stride) != count
        || start < minimum
        || start > v.len() / SECTOR
        || le32(&h, 44) != 0
        || h[52..] != [0; 12]
    {
        return Ok(None);
    }
    let bat = bytes(v, 64, count * 4)?;
    let blocks = bat
        .as_chunks::<4>()
        .0
        .iter()
        .map(|e| u32::from_le_bytes(*e) as u64)
        .filter(|&s| s != 0)
        .collect::<Vec<_>>();
    if blocks.is_empty() {
        return Ok(None);
    }
    Ok(packed(blocks, start, stride))
}

pub(super) fn vmware(v: &View<'_>) -> End {
    let h = read::<80>(v, 0)?;
    if h.starts_with(b"COWD\x01\0\0\0") {
        let capacity = le32(&h, 12);
        let grain = le32(&h, 16);
        let directory = le32(&h, 20);
        let entries = le32(&h, 24);
        let sectors = le32(&h, 28);
        // VMDK3's next free sector follows all directory, grain table
        // and grain allocations. Check every referenced range against it.
        if capacity == 0
            || !grain.is_power_of_two()
            || grain > 0x200000
            || directory == 0
            || entries != capacity.div_ceil(grain * 4096)
            || entries > MAX_BLOCKS / 4096
            || sectors * SECTOR > v.len()
            || directory + (entries * 4).div_ceil(SECTOR) > sectors
        {
            return Ok(None);
        }
        let dirs = bytes(v, directory * SECTOR, entries * 4)?;
        let first = directory + (entries * 4).div_ceil(SECTOR);
        let mut ranges = Vec::new();
        let grains = capacity.div_ceil(grain);
        for (i, entry) in dirs.as_chunks::<4>().0.iter().enumerate() {
            let table = u32::from_le_bytes(*entry) as u64;
            if table == 0 {
                continue;
            }
            if table < first || table + 32 > sectors {
                return Ok(None);
            }
            ranges.push((table, table + 32));
            let data = bytes(v, table * SECTOR, 4096 * 4)?;
            for (j, e) in data.as_chunks::<4>().0.iter().enumerate() {
                let pos = u32::from_le_bytes(*e) as u64;
                if pos == 0 {
                    continue;
                }
                if (i * 4096 + j) as u64 >= grains || pos < first || pos + grain > sectors {
                    return Ok(None);
                }
                ranges.push((pos, pos + grain));
            }
        }
        ranges.sort_unstable();
        let mut end = first;
        for (start, next) in ranges {
            if start < end {
                return Ok(None);
            }
            end = next;
        }
        return Ok((end == sectors).then_some(sectors * SECTOR));
    }
    // Monolithic sparse, uncompressed, with redundant metadata. Both
    // directories must be laid out consecutively with their grain tables.
    let capacity = le64(&h, 12);
    let grain = le64(&h, 20);
    let backup = le64(&h, 48);
    let main = le64(&h, 56);
    let start = le64(&h, 64);
    if !h.starts_with(b"KDMV")
        || !(1..=3).contains(&le32(&h, 4))
        || le32(&h, 8) != 3
        || h[72..79] != *b"\0\n \r\n\0\0"
        || le32(&h, 44) != 512
        || !grain.is_power_of_two()
        || grain > 0x200000
        || capacity == 0
        || capacity.div_ceil(grain) > MAX_BLOCKS
        || le64(&h, 28) != 1
        || le64(&h, 36) == 0
        || backup < 2
        || backup > u32::MAX as u64
        || le64(&h, 36) != backup - 1
        || start > v.len() / SECTOR
    {
        return Ok(None);
    }
    let n = capacity.div_ceil(grain);
    let tables = n.div_ceil(512);
    let dirs = (tables * 4).div_ceil(SECTOR);
    if backup + dirs + tables * 4 != main
        || (main + dirs + tables * 4).next_multiple_of(grain) != start
    {
        return Ok(None);
    }
    let mut blocks = Vec::new();
    let mut copies = [Vec::new(), Vec::new()];
    for (buf, sector) in copies.iter_mut().zip([backup, main]) {
        let directory = bytes(v, sector * SECTOR, tables * 4)?;
        for (i, entry) in directory.as_chunks::<4>().0.iter().enumerate() {
            if u32::from_le_bytes(*entry) as u64 != sector + dirs + 4 * i as u64 {
                return Ok(None);
            }
        }
        *buf = bytes(v, (sector + dirs) * SECTOR, tables * 2048)?;
    }
    if copies[0] != copies[1] {
        return Ok(None);
    }
    for (i, entry) in copies[0].as_chunks::<4>().0.iter().enumerate() {
        let sector = u32::from_le_bytes(*entry) as u64;
        if sector != 0 {
            if i as u64 >= n {
                return Ok(None);
            }
            blocks.push(sector);
        }
    }
    Ok(packed(blocks, start, grain))
}

// A narrow QCOW2 profile with 16-bit refcounts, no sharing, extensions
// affecting allocations, compressed data, snapshots, or backing store.
// Claim each allocated physical cluster once and reconcile both indexes.
pub(super) fn qcow(v: &View<'_>) -> End {
    let h = read::<104>(v, 0)?;
    let version = be32(&h, 4);
    let bits = be32(&h, 20);
    if !h.starts_with(b"QFI\xfb")
        || !matches!(version, 2 | 3)
        || h[8..20] != [0; 12]
        || !(12..=17).contains(&bits)
        || be32(&h, 32) != 0
        || be32(&h, 56) != 1
        || h[60..72] != [0; 12]
        || (version == 3
            && (h[72..96] != [0; 24] || be32(&h, 96) != 4 || !matches!(be32(&h, 100), 104 | 112)))
    {
        return Ok(None);
    }
    let cluster = 1u64 << bits;
    let logical = be64(&h, 24).div_ceil(cluster);
    let entries = be32(&h, 36);
    let l1 = be64(&h, 40);
    let refs = be64(&h, 48);
    // One L1 cluster, one refcount table and one refcount block. Limit
    // the total L2 table bytes to 4 MiB even for huge virtual capacity.
    if logical == 0
        || entries != logical.div_ceil(cluster / 8)
        || entries * 8 > cluster
        || entries * cluster > 4 << 20
        || !refs.is_multiple_of(cluster)
        || refs >= v.len()
    {
        return Ok(None);
    }
    let table = bytes(v, refs, cluster)?;
    let block = be64(&table, 0);
    if !block.is_multiple_of(cluster) || block >= v.len() || table[8..].iter().any(|&b| b != 0) {
        return Ok(None);
    }
    let counts = bytes(v, block, cluster)?;
    let counts = counts.as_chunks::<2>().0;
    let used = counts.iter().take_while(|&&c| c == [0, 1]).count();
    let end = used as u64 * cluster;
    if used < 6 || end > v.len() || counts[used..].iter().any(|&c| c != [0, 0]) {
        return Ok(None);
    }
    let mut claimed = vec![false; used];
    let mut claim = |offset: u64| {
        offset < end
            && offset.is_multiple_of(cluster)
            && !std::mem::replace(&mut claimed[(offset / cluster) as usize], true)
    };
    for address in [0, refs, block, l1] {
        if !claim(address) {
            return Ok(None);
        }
    }
    let mut final_data = false;
    let l1data = bytes(v, l1, entries * 8)?;
    const COPIED: u64 = 1 << 63;
    for (i, pointer) in l1data.as_chunks::<8>().0.iter().enumerate() {
        let pointer = u64::from_be_bytes(*pointer);
        if pointer == 0 {
            continue;
        }
        let l2 = pointer ^ COPIED;
        if !claim(l2) {
            return Ok(None);
        }
        let table = bytes(v, l2, cluster)?;
        for (j, entry) in table.as_chunks::<8>().0.iter().enumerate() {
            let entry = u64::from_be_bytes(*entry);
            if entry == 0 {
                continue;
            }
            let data = entry ^ COPIED;
            if i as u64 * (cluster / 8) + j as u64 >= logical || !claim(data) {
                return Ok(None);
            }
            final_data |= data == end - cluster;
        }
    }
    Ok((final_data && claimed.iter().all(|&b| b)).then_some(end))
}
