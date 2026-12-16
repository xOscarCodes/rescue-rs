//! FAT32's conventional three-sector boot region. FSInfo counters are
//! independent hints and the third sector may be unused or contain code.
use super::{BootRecord, Kind, Volume, io, le16, le32};

fn erased(b: &[u8]) -> bool {
    b.iter().all(|&n| n == 0) || b.iter().all(|&n| n == 255)
}

fn info_signatures(b: &[u8]) -> [u64; 3] {
    [le32(b, 0), le32(b, 484), le32(b, 508)]
}

fn standard_info(b: &[u8]) -> bool {
    info_signatures(b) == [0x4161_5252, 0x6141_7272, 0xaa55_0000]
        && b[4..484]
            .iter()
            .chain(&b[496..508])
            .chain(&b[512..])
            .all(|&n| n == 0)
}

fn info_patch(source: &[u8], target: &[u8]) -> Option<Vec<u8>> {
    if !standard_info(source) || standard_info(target) {
        return None;
    }
    let mut replacement = source.to_vec();
    if erased(target) {
        // A backup's counters can predate file allocations. Mark both
        // counts unknown rather than introducing stale values.
        replacement[488..496].fill(0xff);
    } else {
        // Isolated damage to one signature. Keep this sector's own hints.
        let matches = info_signatures(source)
            .into_iter()
            .zip(info_signatures(target))
            .filter(|(a, b)| a == b)
            .count();
        if matches != 2
            || source[4..484] != target[4..484]
            || source[496..508] != target[496..508]
            || source[512..] != target[512..]
        {
            return None;
        }
        replacement[488..496].copy_from_slice(&target[488..496]);
    }
    Some(replacement)
}

fn code_patch(source: &[u8], target: &[u8]) -> Option<Vec<u8>> {
    if le16(source, 510) != 0xaa55
        || le16(target, 510) == 0xaa55
        || crate::disk::filesystem(source).is_some()
        || &source[..8] == b"EFI PART"
        || le32(source, 0) == 0x4161_5252
        || source[446..510]
            .as_chunks::<16>()
            .0
            .iter()
            .any(|e| matches!(e[0], 0 | 0x80) && e[4] != 0 && le32(e, 8) != 0 && le32(e, 12) != 0)
    {
        return None;
    }
    if !erased(target) && (source[..510] != target[..510] || source[512..] != target[512..]) {
        return None;
    }
    Some(source.to_vec())
}

impl BootRecord {
    pub(super) fn companions(&self, v: &Volume<'_>) -> io::Result<Vec<(u64, Vec<u8>)>> {
        let mut patches = Vec::new();
        if self.kind != Kind::Fat32 || le16(&self.bytes, 48) != 1 {
            return Ok(patches);
        }
        let backup = le16(&self.bytes, 50);
        let reserved = le16(&self.bytes, 14);
        // Both complete groups must fit without overlapping each other or FAT1.
        if backup < 3 || backup + 2 >= reserved {
            return Ok(patches);
        }
        let ss = v.sector as usize;
        let mut from = vec![0; 2 * ss];
        let mut to = vec![0; 2 * ss];
        v.disk.read_at((self.at + 1) * v.sector, &mut from)?;
        let offset = (self.other + 1) * v.sector;
        v.disk.read_at(offset, &mut to)?;
        if let Some(info) = info_patch(&from[..ss], &to[..ss]) {
            patches.push((offset, info));
        }
        // Sector +2 carries no identity or checksum. Require conventional
        // placement and a corroborating pair of FSInfo structures.
        if backup == 6
            && standard_info(&from[..ss])
            && (standard_info(&to[..ss]) || !patches.is_empty())
            && let Some(code) = code_patch(&from[ss..], &to[ss..])
        {
            patches.push((offset + v.sector, code));
        }
        Ok(patches)
    }
}
