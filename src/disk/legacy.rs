//! Additional read-only labels and volume signatures. Fields are read directly
//! from their on-disk offsets, independent of host endianness and alignment.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub(super) fn be16(b: &[u8], p: usize) -> u16 {
    u16::from_be_bytes(b[p..p + 2].try_into().unwrap())
}
pub(super) fn be32(b: &[u8], p: usize) -> u32 {
    u32::from_be_bytes(b[p..p + 4].try_into().unwrap())
}
pub(super) fn be64(b: &[u8], p: usize) -> u64 {
    u64::from_be_bytes(b[p..p + 8].try_into().unwrap())
}

pub(super) fn text(b: &[u8]) -> String {
    let nul = b.iter().position(|&x| x == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..nul])
        .trim_end()
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

// Both BSD and Sun include the checksum word, yielding zero in either order.
fn valid_xor(b: &[u8]) -> bool {
    b.as_chunks::<2>().0.iter().fold(0, |x, w| x ^ le16(w, 0)) == 0
}

fn partition(
    source: &str,
    order: u32,
    kind: String,
    name: String,
    (start, count): (u64, u64),
    unit: u64,
    bytes: u64,
) -> Option<Partition> {
    let units = bytes / unit;
    if start >= units || count == 0 || count > units - start {
        return None;
    }
    Some(Partition {
        order: Some(order),
        offset: start * unit,
        size: count * unit,
        kind,
        name,
        filesystem: None,
        source: source.into(),
    })
}

// The driver descriptor can legitimately specify a different physical block
// size than the current reader's logical sector size. If it was overwritten,
// require the map to describe its own storage before accepting the fallback.
fn apple(view: &View<'_>, head: &[u8]) -> io::Result<Option<Vec<Partition>>> {
    let descriptor = &head[..2] == b"ER";
    let unit = if descriptor {
        let Ok(unit) = sector_size(be16(head, 2) as u32) else {
            return Ok(None);
        };
        unit
    } else {
        512
    };
    let Some(first) = head.get(unit as usize..unit as usize + 512) else {
        return Ok(None);
    };
    let count = be32(first, 4) as u64;
    if &first[..2] != b"PM" || count == 0 || count > MAX_PARTS as u64 || count >= view.len() / unit
    {
        return Ok(None);
    }
    let mut entries = Vec::new();
    let mut has_map = false;
    let mut block = [0; 512];
    for i in 1..=count {
        view.read_at(i * unit, &mut block)?;
        let start = be32(&block, 8) as u64;
        let size = be32(&block, 12) as u64;
        let kind = text(&block[48..80]);
        if &block[..2] != b"PM"
            || be32(&block, 4) as u64 != count
            || kind.is_empty()
            || be32(&block, 80) as u64 + be32(&block, 84) as u64 > size
        {
            return Ok(None);
        }
        if kind.eq_ignore_ascii_case("Apple_partition_map") {
            if has_map || start != 1 || size < count {
                return Ok(None);
            }
            has_map = true;
        } else if start <= count {
            return Ok(None);
        }
        let Some(p) = partition(
            "APM",
            i as u32,
            kind,
            text(&block[16..48]),
            (start, size),
            unit,
            view.len(),
        ) else {
            return Ok(None);
        };
        entries.push(p);
    }
    Ok((descriptor || has_map).then_some(entries))
}

fn sun(b: &[u8], unit: u64, bytes: u64) -> Option<Vec<Partition>> {
    if be16(b, 508) != 0xdabe || !valid_xor(b) {
        return None;
    }
    let sectors = be16(b, 436) as u64 * be16(b, 438) as u64;
    if sectors == 0 {
        return None;
    }
    let mut entries = Vec::new();
    for i in 0..8 {
        let tag = b[143 + i * 4];
        let count = be32(b, 448 + i * 8) as u64;
        if count == 0 || matches!(tag, 0 | 5) {
            continue;
        }
        let start = be32(b, 444 + i * 8) as u64 * sectors;
        entries.push(partition(
            "Sun",
            i as u32,
            format!("0x{tag:02x}"),
            format!("s{i}"),
            (start, count),
            unit,
            bytes,
        )?);
    }
    Some(entries)
}

fn solaris(head: &[u8], bytes: u64) -> Option<Vec<Partition>> {
    let b = head.get(512..1024)?;
    let n = le16(b, 30) as usize;
    if le32(b, 12) != 0x600ddeee
        || le16(b, 508) != 0xdabe
        || !(1..=16).contains(&n)
        || !valid_xor(b)
    {
        return None;
    }
    let unit = sector_size(le16(b, 28) as u32).ok()?;
    let mut entries = Vec::new();
    for (i, e) in b[72..72 + n * 12].as_chunks::<12>().0.iter().enumerate() {
        let tag = le16(e, 0);
        let count = le32(e, 8) as u64;
        if count == 0 || matches!(tag, 0 | 5) {
            continue;
        }
        entries.push(partition(
            "Solaris VTOC",
            i as u32,
            format!("0x{tag:02x}"),
            format!("s{i}"),
            (le32(e, 4) as u64, count),
            unit,
            bytes,
        )?);
    }
    Some(entries)
}

// Classic BSD disklabels on x86 usually live in sector 1. A number of
// architectures instead put the label in sector 0 after 64 bytes of boot code.
fn bsd(head: &[u8], ss: u64, bytes: u64) -> Option<(Vec<Partition>, bool)> {
    const MAGIC: u32 = 0x82564557;
    for pos in [ss as usize, 512, 64, 0] {
        let Some(b) = head.get(pos..pos + 404) else {
            continue;
        };
        let (word, int) = if le32(b, 0) == MAGIC {
            (
                le16 as fn(&[u8], usize) -> u16,
                le32 as fn(&[u8], usize) -> u32,
            )
        } else if be32(b, 0) == MAGIC {
            (be16 as _, be32 as _)
        } else {
            continue;
        };
        let n = word(b, 138) as usize;
        if int(b, 132) != MAGIC || !(1..=16).contains(&n) {
            continue;
        }
        // GNU Parted can emit a disklabel with a stale d_checksum but
        // a valid DEC Alpha checksum over the entire first boot block.
        let alpha = !valid_xor(&b[..148 + n * 16]);
        if alpha
            && !(pos == 64
                && head.len() >= 512
                && le32(b, 0) == MAGIC
                && head[..504]
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .fold(0u64, |sum, w| sum.wrapping_add(le64(w, 0)))
                    == le64(head, 504)
                && le64(head, 504) != 0)
        {
            continue;
        }
        let unit = sector_size(int(b, 40)).ok()?;
        let mut entries = Vec::new();
        for (i, e) in b[148..148 + n * 16].as_chunks::<16>().0.iter().enumerate() {
            let tag = e[12];
            if tag == 0 {
                continue;
            }
            let name = char::from(b'a' + i as u8).to_string();
            entries.push(partition(
                "BSD disklabel",
                i as u32,
                format!("0x{tag:02x}"),
                name,
                (int(e, 4) as u64, int(e, 0) as u64),
                unit,
                bytes,
            )?);
        }
        return Some((entries, alpha));
    }
    None
}

// Original Xbox, without third-party partition extensions. The marker alone
// is weak, so require at least one FATX boot record at a standard boundary.
fn xbox(view: &View<'_>, head: &[u8]) -> io::Result<Option<Vec<Partition>>> {
    if head.get(0x600..0x604) != Some(b"BRFR") {
        return Ok(None);
    }
    let mut found = false;
    let mut entries = Vec::new();
    let offsets = [
        0x80000,
        0x2ee80000,
        0x5dc80000,
        0x8ca80000,
        0xabe80000,
        view.len(),
    ];
    for (i, (pair, letter)) in offsets
        .windows(2)
        .zip(["X", "Y", "Z", "C", "E"])
        .enumerate()
    {
        let start = pair[0];
        let size = pair[1].min(view.len()).saturating_sub(start);
        if size < 4096 {
            continue;
        }
        let mut b = [0; 16];
        view.read_at(start, &mut b)?;
        found |= fatx(&b);
        entries.push(Partition {
            order: Some(i as u32 + 1),
            offset: start,
            size,
            kind: "FATX".into(),
            name: letter.into(),
            filesystem: None,
            source: "Xbox".into(),
        });
    }
    Ok(found.then_some(entries))
}

fn humax(b: &[u8], unit: u64, bytes: u64) -> Option<Vec<Partition>> {
    // Humax stores each 32-bit word reversed, including the final trailer.
    if &b[508..510] != b"\xaa\x55" {
        return None;
    }
    let mut sector = [0; 512];
    sector.copy_from_slice(b);
    for word in sector.as_chunks_mut::<4>().0 {
        word.reverse();
    }
    let mut entries = Vec::new();
    for (i, e) in sector[446..510].as_chunks::<16>().0.iter().enumerate() {
        let count = be32(e, 4) as u64;
        if count == 0 {
            continue;
        }
        let start = be32(e, 12) as u64;
        if start == 0 {
            return None;
        }
        entries.push(partition(
            "Humax",
            i as u32 + 1,
            "Humax".into(),
            String::new(),
            (start, count),
            unit,
            bytes,
        )?);
    }
    Some(entries)
}

pub(super) fn tables(view: &View<'_>, layout: &mut Layout, arch: Architecture) -> io::Result<()> {
    if view.len() < 512 {
        return Ok(());
    }
    let mut buf = [0; 4096 + 512];
    let head = &mut buf[..view.len().min(4608) as usize];
    view.read_at(0, head)?;
    let unit = layout.sector_size as u64;
    let first = &head[..512];
    let (scheme, mut entries) = if arch.accepts(Architecture::Apm)
        && let Some(ps) = apple(view, head)?
    {
        (Architecture::Apm, ps)
    } else if arch.accepts(Architecture::Sun)
        && let Some(ps) = sun(first, unit, view.len())
    {
        (Architecture::Sun, ps)
    } else if arch.accepts(Architecture::Solaris)
        && let Some(ps) = solaris(head, view.len())
    {
        (Architecture::Solaris, ps)
    } else if arch.accepts(Architecture::Bsd)
        && let Some((ps, alpha)) = bsd(head, unit, view.len())
    {
        if alpha {
            layout.warnings.push(
                "BSD label checksum mismatch. Used the valid Alpha boot block checksum.".into(),
            );
        }
        (Architecture::Bsd, ps)
    } else if arch.accepts(Architecture::Xbox)
        && let Some(ps) = xbox(view, head)?
    {
        (Architecture::Xbox, ps)
    } else if arch.accepts(Architecture::Humax)
        && let Some(ps) = humax(first, unit, view.len())
    {
        (Architecture::Humax, ps)
    } else {
        return Ok(());
    };
    entries.sort_by_key(|p| p.offset);
    if entries.is_empty() || overlaps(&entries) {
        return Ok(());
    }
    if scheme == Architecture::Apm && &head[..2] != b"ER" {
        layout
            .warnings
            .push("Missing Apple driver descriptor. Assumed 512-byte map blocks.".into());
    }
    if scheme == Architecture::Xbox {
        layout.warnings.push("Assumed standard Xbox partition boundaries through the end of the image. Check for custom layouts before export.".into());
    }
    layout.scheme = scheme.name().into();
    layout.partitions = entries;
    Ok(())
}

// Reiser4's format block follows its 4 KiB master block at 64 KiB.
// Deep VMFS discovery works backwards from the volume header instead of
// adding a megabyte of lookahead to every read.
const BTRFS_END: usize = 65536 + 4096;
pub(super) const LOOKAHEAD: usize = BTRFS_END + 512;
pub(super) const VMFS_AT: u64 = 1 << 20;

fn fatx(b: &[u8]) -> bool {
    &b[..4] == b"FATX" && le32(b, 8).is_power_of_two() && le32(b, 8) <= 128 && le32(b, 12) > 0
}

fn uuid(b: &[u8]) -> bool {
    b[36] == 0
        && b[..36].iter().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                *c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

fn luks(b: &[u8], budget: &mut Probes) -> Option<(&'static str, u64)> {
    match be16(b, 6) {
        // The payload offset in LUKS1 is in 512-byte sectors irrespective of
        // the disk's logical sector size. No total device length is stored.
        1 if uuid(&b[168..208])
            && be32(b, 104) >= 2
            && (1..=4096).contains(&be32(b, 108))
            && be32(b, 164) > 0
            && b[8..104]
                .as_chunks::<32>()
                .0
                .iter()
                .all(|field| field[0].is_ascii_graphic() && field.contains(&0)) =>
        {
            Some(("LUKS1", be32(b, 104) as u64 * 512))
        }
        2 if uuid(&b[168..208]) && be64(b, 256) == 0 && &b[72..79] == b"sha256\0" => {
            let size = be64(b, 8);
            if !size.is_power_of_two() || !(16384..=65536).contains(&size) {
                return None;
            }
            let header = b.get(..size as usize)?;
            if header[4096] != b'{' || !budget.allow(header.len()) {
                return None;
            }
            let mut hash = Sha256::new();
            hash.update(&header[..448]);
            hash.update([0; 64]);
            hash.update(&header[512..]);
            if hash.finalize()[..] != header[448..480] {
                return None;
            }
            Some(("LUKS2", size))
        }
        _ => None,
    }
}

pub(crate) fn hfs(b: &[u8]) -> Option<(&'static str, u64)> {
    match &b[..2] {
        b"BD" => {
            let count = be16(b, 18);
            let size = be32(b, 20);
            let first = be16(b, 28);
            if !size.is_multiple_of(512)
                || size == 0
                || count == 0
                || be16(b, 34) > count
                || first < 4
                || b[36] > 27
            {
                return None;
            }
            // First allocation block is in 512-byte sectors. Leave room
            // beyond the allocation area for the alternate MDB and trailer.
            let length = first as u64 * 512 + count as u64 * size as u64 + 1024;
            (length <= 2049_u64 << 30).then_some(("HFS", length))
        }
        b"H+" | b"HX" => {
            let fs = match (&b[..2], be16(b, 2)) {
                (b"H+", 4) => "HFS+",
                (b"HX", 5) => "HFSX",
                _ => return None,
            };
            let count = be32(b, 44);
            let size = be32(b, 40);
            let length = count as u64 * size as u64;
            (size.is_power_of_two() && size >= 512 && be32(b, 48) <= count && length >= 4096)
                .then_some((fs, length))
        }
        _ => None,
    }
}

fn apfs(b: &[u8], budget: &mut Probes) -> Option<u64> {
    let size = le32(b, 36);
    let blocks = le64(b, 40);
    let checkpoints = (le32(b, 104) & 0x7fffffff) as u64 + le32(b, 108) as u64;
    if !size.is_power_of_two()
        || !(4096..=65536).contains(&size)
        || blocks <= checkpoints
        || le64(b, 8) != 1
        || le16(b, 24) != 1
    {
        return None;
    }
    // APFS Fletcher-64 includes the two checksum words *after* the data.
    // With at most 16,384 words both cumulative sums fit in u64.
    let block = b.get(..size as usize)?;
    if !budget.allow(block.len()) {
        return None;
    }
    let (mut a, mut c) = (0u64, 0u64);
    for word in block[8..]
        .as_chunks::<4>()
        .0
        .iter()
        .chain(block[..8].as_chunks::<4>().0)
    {
        a += le32(word, 0) as u64;
        c += a;
    }
    if !a.is_multiple_of(u32::MAX as u64) || !c.is_multiple_of(u32::MAX as u64) {
        return None;
    }
    blocks.checked_mul(size as u64)
}

fn btrfs(s: &[u8], budget: &mut Probes) -> Option<u64> {
    let sector = le32(s, 144);
    let node = le32(s, 148);
    let total = le64(s, 112);
    // A multi-device filesystem's aggregate length is not the size to export.
    let size = le64(s, 209);
    if le64(s, 48) != 65536
        || !sector.is_power_of_two()
        || !(4096..=65536).contains(&sector)
        || !node.is_power_of_two()
        || !(sector..=65536).contains(&node)
        || le64(s, 136) == 0
        || le64(s, 120) > total
        || le32(s, 233) != sector
        || size > total
        || size < BTRFS_END as u64
        || le64(s, 217) > size
        || !size.is_multiple_of(sector as u64)
    {
        return None;
    }
    if !budget.allow(s.len()) {
        return None;
    }
    let valid = match le16(s, 196) {
        0 => {
            // Castagnoli CRC, unlike the IEEE CRC used by GPT.
            let mut crc = u32::MAX;
            for &byte in &s[32..] {
                crc ^= byte as u32;
                for _ in 0..8 {
                    crc = (crc >> 1) ^ (0x82f63b78 & (0u32.wrapping_sub(crc & 1)));
                }
            }
            !crc == le32(s, 0)
        }
        2 => Sha256::digest(&s[32..])[..] == s[..32],
        _ => false,
    };
    valid.then_some(size)
}

fn ufs(s: &[u8], version2: bool, offset: u64) -> Option<u64> {
    let magic = if version2 { 0x19540119 } else { 0x00011954 };
    let (word, wide) = if le32(s, 1372) == magic {
        (
            le32 as fn(&[u8], usize) -> u32,
            le64 as fn(&[u8], usize) -> u64,
        )
    } else if be32(s, 1372) == magic {
        (be32 as _, be64 as _)
    } else {
        return None;
    };
    let block = word(s, 48);
    let frag = word(s, 52);
    let count = if version2 {
        if wide(s, 1000) != offset {
            return None;
        }
        wide(s, 1080)
    } else {
        word(s, 36) as u64
    };
    if !block.is_power_of_two()
        || !(4096..=65536).contains(&block)
        || !frag.is_power_of_two()
        || !(512..=block).contains(&frag)
        || block / frag != word(s, 56)
        || word(s, 44) == 0
    {
        return None;
    }
    let size = count.checked_mul(frag as u64)?;
    (size >= offset + 8192).then_some(size)
}

// Called after a successful UFS2 probe. fs_sblockloc distinguishes
// an 8 KiB primary from a 64 KiB primary when extracting replica IDs.
fn ufs2_header(b: &[u8]) -> &[u8] {
    if ufs(&b[8192..], true, 8192).is_some() {
        &b[8192..]
    } else {
        &b[65536..]
    }
}

fn jfs(s: &[u8]) -> Option<u64> {
    let block = le32(s, 16);
    let physical = le32(s, 24);
    if !matches!(le32(s, 4), 1 | 2)
        || !block.is_power_of_two()
        || !(512..=65536).contains(&block)
        || !physical.is_power_of_two()
        || !(512..=block).contains(&physical)
        || le16(s, 20) != block.ilog2() as u16
        || le16(s, 28) != physical.ilog2() as u16
        || le32(s, 32) < 8192
        || le64(s, 8) == 0
    {
        return None;
    }
    // s_size excludes the inline log and fsck workspace. Their extents
    // store 24-bit block counts in aggregate blocks, not hardware blocks.
    let extra = (le32(s, 72) & 0xffffff) + (le32(s, 80) & 0xffffff);
    let bytes = le64(s, 8).checked_mul(physical as u64)?;
    bytes
        .checked_add(extra as u64 * block as u64)
        .filter(|&size| size >= 65536)
}

fn lvm2(s: &[u8]) -> Option<u64> {
    let at = le32(s, 20) as usize;
    if le64(s, 8) != 1
        || &s[24..32] != b"LVM2 001"
        || !(32..=472).contains(&at)
        || !s[at..at + 32].iter().all(u8::is_ascii_alphanumeric)
    {
        return None;
    }
    // LVM2 uses the reflected IEEE polynomial with a custom initial value
    // and no final complement.
    let mut crc = crc32fast::Hasher::new_with_initial(!0xf597a6cf);
    crc.update(&s[20..]);
    let size = le64(s, at + 32);
    (!crc.finalize() == le32(s, 16) && size >= 4096 && size.is_multiple_of(512)).then_some(size)
}

// TestDisk lvm.h, pv_disk_v2_t. The classic "HM" label has two
// versions that predate LVM2. Its extent allocation map uses 4-byte entries.
fn lvm1(b: &[u8], sector: u64) -> Option<u64> {
    let sectors = le32(b, 444);
    let extent = le32(b, 452);
    let total = le32(b, 456);
    if !matches!(le16(b, 2), 1 | 2)
        || !b[172..=236].contains(&0)
        || le32(b, 436) > 1
        || !matches!(le32(b, 440), 0 | 2)
        || !(2..=1 << 31).contains(&sectors)
        || le32(b, 448) > 256
        || !(16..=1 << 25).contains(&extent)
        || !extent.is_multiple_of(16)
        || total > le32(b, 40) / 4
        || total > sectors / extent
        || le32(b, 460) > total
    {
        return None;
    }
    Some(sectors as u64 * sector)
}

fn sysv4(s: &[u8]) -> Option<u64> {
    // Release 4 aligns s_fsize to a four-byte boundary. Release 2
    // shares the magic but uses different field offsets.
    let (half, word) = if le32(s, 504) == 0xfd187e20 {
        (
            le16 as fn(&[u8], usize) -> u16,
            le32 as fn(&[u8], usize) -> u32,
        )
    } else if be32(s, 504) == 0xfd187e20 {
        (be16 as _, be32 as _)
    } else {
        return None;
    };
    let kind = word(s, 508);
    let zones = word(s, 4);
    let first = half(s, 0) as u32;
    if !(1..=3).contains(&kind)
        || first < 2
        || first >= zones
        || half(s, 8) > 50
        || half(s, 212) > 100
        || word(s, 432) > zones - first
    {
        return None;
    }
    Some(zones as u64 * (512 << (kind - 1)))
}

fn os2(b: &[u8]) -> Option<(&'static str, u64)> {
    // FAT and NTFS are tested first. A generic IBM OEM identifier also
    // appears on DOS disks, so require HPFS evidence beyond the OEM field.
    let sector = sector_size(le16(b, 11) as u32).ok()?;
    if &b[3..6] == b"IBM"
        && (&b[54..62] == b"HPFS    " || b.get(8192..8196) == Some(&0xf995e849u32.to_le_bytes()))
    {
        let count = match le16(b, 19) {
            0 => le32(b, 32),
            n => n as u32,
        };
        return (count >= 18).then_some(("HPFS", count as u64 * sector));
    }
    // TestDisk's Boot Manager length is one cylinder. No reliable
    // physical cylinder geometry exists for a raw image.
    (&b[54..62] == b"FAT     ").then_some(("OS/2 Boot Manager", sector))
}

fn swap_v0(b: &[u8], budget: &mut Probes) -> Option<u64> {
    // Page zero contains the bitmap itself and must be marked unavailable.
    // Requiring a usable page near the start also distinguishes an 8 KiB
    // bitmap from its second half when scanned on a 4 KiB boundary.
    if b[0] & 1 != 0 || b[0] == 0 {
        return None;
    }
    for page in [4096, 8192] {
        if b.get(page - 10..page) == Some(b"SWAP-SPACE") && budget.allow(page) {
            let map = &b[..page - 10];
            let last = map.iter().rposition(|&x| x != 0)?;
            let pages = last * 8 + (8 - map[last].leading_zeros() as usize);
            return Some(pages as u64 * page as u64);
        }
    }
    None
}

// TestDisk vmfs.h places the volume and LVM headers in consecutive sectors.
pub(super) fn vmfs(b: &[u8]) -> Option<u64> {
    let s = b.get(..1024)?;
    if le32(s, 0) != 0xc001d00d || !(1..=20).contains(&le32(s, 4)) {
        return None;
    }
    let size = le64(s, 512);
    (size >= VMFS_AT + 1024 && size.is_multiple_of(512)).then_some(size)
}

fn cramfs(b: &[u8]) -> Option<(usize, u64)> {
    // A padded image includes its 512-byte boot area in both the declared
    // size and the absolute root directory offset. Without this check an
    // unpadded filesystem could also appear one sector early.
    for at in [0, 512] {
        let s = b.get(at..at + 76)?;
        if le32(s, 0) != 0x28cd3d45 || &s[16..32] != b"Compressed ROMFS" {
            continue;
        }
        let size = le32(s, 4) as usize;
        let root = (le32(s, 72) >> 6) as usize * 4;
        let padded = root == 512 + 76 && le32(s, 8) & 0x400 == 0;
        if padded == (at == 512) && size >= at + 76 && root <= size {
            return Some((at, size as u64));
        }
    }
    None
}

fn extra(b: &[u8], budget: &mut Probes) -> Option<(&'static str, u64)> {
    if b.len() < 512 {
        return None;
    }
    if &b[1..13] == b"Nw_PaRtItIoN" {
        // The count is the aligned int32 at byte 20 in disk_netware.
        let count = le32(b, 20);
        return (count != 0).then_some(("NetWare", count as u64 * budget.sector));
    }
    if &b[..2] == b"HM"
        && b.len() >= 1024
        && let Some(size) = lvm1(b, budget.sector)
    {
        return Some(("LVM1", size));
    }
    if b[510..512] == [0x55, 0xaa]
        && let Some(value) = os2(b)
    {
        return Some(value);
    }
    if &b[32..36] == b"NXSB" {
        return Some(("APFS", apfs(b, budget)?));
    }
    if &b[..6] == b"LUKS\xba\xbe" {
        return luks(b, budget);
    }
    if fatx(b) {
        return Some(("FATX", 4096));
    }
    if &b[..4] == b"WBFS" && (9..=12).contains(&b[8]) && (15..=31).contains(&b[9]) && be32(b, 4) > 0
    {
        return Some(("WBFS", (be32(b, 4) as u64) << b[8]));
    }
    if let Some((_, size)) = cramfs(b) {
        return Some(("cramfs", size));
    }
    if &b[3..16] == b"ReFS\0\0\0\0\0\0\0\0\0"
        && &b[16..20] == b"FSRS"
        && le64(b, 24) > 0
        && le32(b, 36).is_power_of_two()
        && le32(b, 36) <= 128
    {
        return Some((
            "ReFS",
            le64(b, 24).checked_mul(sector_size(le32(b, 32)).ok()?)?,
        ));
    }
    let s = b.get(512..1024)?;
    if let Some(size) = sysv4(s) {
        return Some(("SysV4", size));
    }
    if &s[..8] == b"LABELONE" {
        return Some(("LVM2", lvm2(s)?));
    }
    if le32(s, 32) == 0x42465331
        && le32(s, 68) == 0xdd121031
        && le32(s, 112) == 0x15b6830e
        && (9..=16).contains(&le32(s, 44))
        && le32(s, 40) == 1 << le32(s, 44)
        && le64(s, 48) > 1
        && le64(s, 56) <= le64(s, 48)
    {
        return Some(("BeFS", le64(s, 48).checked_mul(le32(s, 40) as u64)?));
    }
    let s = b.get(1024..1536)?;
    if let Some(v) = hfs(s) {
        return Some(v);
    }
    if le32(s, 0) == 0xf2f52010
        && (9..=12).contains(&le32(s, 8))
        && le32(s, 12) == 12 - le32(s, 8)
        && le32(s, 16) == 12
        && le32(s, 20) == 9
        && le32(s, 48) > 0
        && le64(s, 36) >= le32(s, 48) as u64 * 512
    {
        return Some(("F2FS", le64(s, 36).checked_mul(4096)?));
    }
    if le32(s, 0) == 1 || be32(s, 0) == 1 {
        let word = if le32(s, 0) == 1 { le32 } else { be32 };
        for page in [4096, 8192, 16384, 32768, 65536] {
            if b.get(page - 10..page) == Some(b"SWAPSPACE2")
                && word(s, 4) > 0
                && word(s, 8) < word(s, 4)
                && word(s, 8) as usize <= (page - 1546) / 4
            {
                return Some(("Linux swap", (word(s, 4) as u64 + 1) * page as u64));
            }
        }
    }
    if let Some(size) = swap_v0(b, budget) {
        return Some(("Linux swap v0", size));
    }
    // vb_offset and vb_size describe boot data, not the full ZFS member.
    if let Some(s) = b.get(8192..16384)
        && le64(s, 0) == 0x2f5b007b10c
        && le64(s, 8) == 1
    {
        return Some(("ZFS", 16384));
    }
    let s = b.get(8192..8192 + 2048)?;
    if let Some(size) = ufs(s, false, 8192) {
        return Some(("UFS1", size));
    }
    if let Some(size) = ufs(s, true, 8192) {
        return Some(("UFS2", size));
    }
    let s = b.get(32768..32768 + 2048)?;
    if &s[..7] == b"\x01CD001\x01"
        && le32(s, 80) == be32(s, 84)
        && le16(s, 128) == be16(s, 130)
        && matches!(le16(s, 128), 512 | 1024 | 2048)
    {
        let size = le32(s, 80) as u64 * le16(s, 128) as u64;
        return (size >= 18 * 2048).then_some(("ISO9660", size));
    }
    if &s[..4] == b"JFS1" {
        return Some(("JFS", jfs(s)?));
    }
    let s = b.get(65536..65536 + 512)?;
    if be32(s, 0) == 0x01161970
        && be32(s, 4) == 1
        && be32(s, 16) == 100
        && be32(s, 28) == 1900
        && (9..=12).contains(&be32(s, 40))
        && be32(s, 36) == 1 << be32(s, 40)
    {
        return Some(("GFS2", 65536 + be32(s, 36) as u64));
    }
    if &s[..8] == b"ReIsEr4\0" && le16(s, 18) == 4096 {
        let format = b.get(65536 + 4096..LOOKAHEAD)?;
        let blocks = le64(format, 0);
        if blocks >= 18 && le64(format, 8) <= blocks && le64(format, 16) < blocks {
            return Some(("Reiser4", blocks.checked_mul(4096)?));
        }
    }
    let s = b.get(65536..BTRFS_END)?;
    if &s[64..72] == b"_BHRfS_M" {
        return Some(("Btrfs", btrfs(s, budget)?));
    }
    if matches!(&s[52..61], b"ReIsEr2Fs" | b"ReIsEr3Fs" | b"ReIsErFs\0")
        && le32(s, 0) >= 100
        && le32(s, 4) <= le32(s, 0)
        && le32(s, 8) < le32(s, 0)
        && matches!(le16(s, 44), 4096 | 8192)
        && matches!(le16(s, 50), 1 | 2)
    {
        return Some(("ReiserFS", le32(s, 0) as u64 * le16(s, 44) as u64));
    }
    ufs(s, true, 65536).map(|size| ("UFS2", size))
}

// One instance per scan window or table entry. Plausible but corrupt headers
// can overlap at every sector, amplifying checksum work by 128 times. Charge
// expensive probes only after geometry checks and fail explicitly on exhaustion.
pub(super) struct Probes {
    remaining: Option<usize>,
    sector: u64,
}
impl Probes {
    pub(super) fn new(bytes: usize, sector: u64) -> Self {
        Self {
            remaining: Some(4 * bytes),
            sector,
        }
    }

    pub(super) fn allow(&mut self, bytes: usize) -> bool {
        self.remaining = self.remaining.and_then(|n| n.checked_sub(bytes));
        self.remaining.is_some()
    }

    pub(super) fn probe(&mut self, b: &[u8]) -> io::Result<Option<(&'static str, u64)>> {
        let result = filesystem(b).or_else(|| extra(b, self));
        if self.remaining.is_none() {
            return Err(invalid("too many overlapping volume checksum probes"));
        }
        Ok(result)
    }
}

pub(super) fn header_only(fs: &str) -> bool {
    matches!(
        fs,
        "LUKS1" | "LUKS2" | "FATX" | "ZFS" | "GFS2" | "OS/2 Boot Manager"
    )
}

// Called only after probe() on the same bytes. Do not use any volume label
// as a path and do not replace a partition name supplied by its table.
pub(super) fn label(fs: &str, b: &[u8]) -> String {
    let bytes = match fs {
        "UFS1" => &b[8192 + 212..8192 + 724],
        "UFS2" => &ufs2_header(b)[212..680],
        "LVM1" => &b[172..300],
        "HPFS" => &b[43..54],
        "SysV4" => &b[950..956],
        "GFS2" => &b[65536 + 160..65536 + 224],
        "Reiser4" => &b[65536 + 36..65536 + 52],
        "HFS" => &b[1061..1061 + b[1060] as usize],
        "F2FS" => {
            return char::decode_utf16(
                b[1148..1536]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|w| le16(w, 0))
                    .take_while(|&c| c != 0),
            )
            .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
            .filter(|c| !c.is_control())
            .collect();
        }
        "LUKS2" => &b[24..72],
        "Btrfs" => &b[65536 + 299..65536 + 555],
        "ReiserFS" => &b[65536 + 100..65536 + 116],
        "JFS" => &b[32768 + 152..32768 + 168],
        "ISO9660" => &b[32808..32840],
        "Linux swap" => &b[1052..1068],
        "BeFS" => &b[512..544],
        "cramfs" => {
            let Some((at, _)) = cramfs(b) else {
                return String::new();
            };
            &b[at + 48..at + 64]
        }
        _ => return String::new(),
    };
    text(bytes)
}

// Recognize nested containers without mixing overlapping address spaces
// into the flat partition list. A deep scan still probes child volumes.
pub(super) fn nested(p: &Partition, b: &[u8], layout_bytes: u64, ss: u64) -> Option<String> {
    fn valid(mut v: Vec<Partition>) -> bool {
        v.sort_by_key(|p| p.offset);
        !v.is_empty() && !overlaps(&v)
    }
    match p.kind.as_str() {
        "0xa5" | "0xa6" | "0xa9"
            if bsd(b, ss, layout_bytes).is_some_and(|(v, alpha)| !alpha && valid(v)) =>
        {
            Some("BSD disklabel".into())
        }
        "0x82" | "0xbf" if solaris(b, p.size).is_some_and(valid) => Some("Solaris VTOC".into()),
        _ => None,
    }
}

// APFS checkpoints and UFS cylinder groups can contain many valid copies.
// Record only in-bounds hits. Each map is bounded by the candidate limit.
#[derive(Default)]
pub(super) struct Replicas {
    expected: BTreeSet<(u64, &'static str, u64)>,
    covered: BTreeMap<(&'static str, [u8; 16]), u64>,
}
impl Replicas {
    pub(super) fn duplicate(&mut self, b: &[u8], start: u64, fs: &'static str, size: u64) -> bool {
        let backup = match fs {
            "F2FS" => Some(4096),
            "JFS" => Some(32768),
            _ => None,
        };
        if let Some(delta) = backup {
            if self.expected.remove(&(start, fs, size)) {
                return true;
            }
            self.expected.insert((start + delta, fs, size));
            return false;
        }
        let id = match fs {
            "APFS" => &b[72..88],
            "UFS1" => &b[8192 + 144..8192 + 152],
            "UFS2" => &ufs2_header(b)[144..152],
            _ => return false,
        };
        let mut key = [0; 16];
        key[..id.len()].copy_from_slice(id);
        if key == [0; 16] {
            return false;
        }
        let end = self.covered.entry((fs, key)).or_default();
        if start < *end {
            return true;
        }
        *end = start + size;
        false
    }
}
