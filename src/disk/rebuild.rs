//! Rebuild tables only from explicit, non-overlapping volume selections.
//! A rebuilt table is a hypothesis. It does not restore bootloader code.
use super::*;
use sha2::{Digest, Sha256};
use std::ops::Range;

mod manual;
mod records;
pub use manual::layout_from_file;

/// Partition table to create on the new image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Table {
    Mbr,
    Gpt,
}

/// A volume selected for DOS partition table reconstruction. Offsets are
/// absolute bytes, independent of the order of the input selections.
#[derive(Debug, Default, Clone, Copy, Serialize)]
pub struct MbrPartition {
    pub offset: u64,
    /// Place this volume inside the extended container.
    pub logical: bool,
    /// Override the filesystem's default one-byte type.
    pub kind: Option<u8>,
    /// Mark a primary partition as the active boot target.
    pub active: bool,
}

struct Volume {
    logical: bool,
    active: bool,
    start: u64,
    count: u64,
    kind: u8,
    filesystem: Option<&'static str>,
    gpt_type: [u8; 16],
    name: String,
}

// All table builders reserve the same metadata and enforce the same LBA limits.
fn usable(view: &View<'_>, ss: u64, table: Table, n: usize) -> io::Result<Range<u64>> {
    let count = view.len() / ss;
    let span = 16384 / ss;
    let (first, end, limit) = match table {
        Table::Mbr => (1, count, 515),
        Table::Gpt => (2 + span, count.saturating_sub(span + 1), 128),
    };
    if !view.len().is_multiple_of(ss) || n == 0 || n > limit {
        return Err(invalid(format!(
            "select 1..={limit} volumes in a sector-aligned image"
        )));
    }
    // A previously valid GPT takes precedence over all MBR entries. Do not
    // write a new MBR that readers will silently ignore.
    if table == Table::Mbr && (gpt(view, ss, true)?.is_some() || gpt(view, ss, false)?.is_some()) {
        return Err(invalid("a GPT is still present, cannot rebuild as MBR"));
    }
    Ok(first..end)
}

fn check_mbr_type(kind: u8) -> io::Result<()> {
    if matches!(kind, 0 | 0xee) || extended(kind) {
        return Err(invalid(
            "empty, extended and protective MBR types are reserved",
        ));
    }
    Ok(())
}

// Consume an ordered byte range, keeping the remaining free space in LBAs.
// Compare against remaining capacity before adding the untrusted length.
fn place(
    free: &mut Range<u64>,
    ss: u64,
    table: Table,
    offset: u64,
    size: u64,
) -> io::Result<(u64, u64)> {
    let start = offset / ss;
    let count = size / ss;
    if !offset.is_multiple_of(ss) || !free.contains(&start) {
        return Err(invalid("unaligned, overlapping or reserved volume start"));
    }
    if !size.is_multiple_of(ss)
        || count == 0
        || count > free.end - start
        || (table == Table::Mbr && start + count - 1 > u32::MAX as u64)
    {
        return Err(invalid("volume does not fit the partition table or image"));
    }
    free.start = start + count;
    Ok((start, count))
}

fn volumes(
    view: &View<'_>,
    selections: &[MbrPartition],
    ss: u64,
    table: Table,
    backups: &records::Records,
) -> io::Result<Vec<Volume>> {
    let mut free = usable(view, ss, table, selections.len())?;
    let mut starts = selections.to_vec();
    starts.sort_unstable_by_key(|v| v.offset);
    let mut list = Vec::new();
    for selection in starts {
        let start = selection.offset;
        if let Some(kind) = selection.kind {
            check_mbr_type(kind)?;
        }
        if !start.is_multiple_of(ss) || !free.contains(&(start / ss)) {
            return Err(invalid("unaligned, overlapping or reserved volume start"));
        }
        let mut b = [0; 2048];
        let n = (view.len() - start).min(b.len() as u64) as usize;
        view.read_at(start, &mut b[..n])?;
        let primary = filesystem(&b[..n]);
        let (label, bytes) = match (primary, backups.get(&start)) {
            (None, Some(record)) => (record.label, record.bytes),
            (Some(geometry), None) => geometry,
            (Some(_), Some(_)) => {
                return Err(invalid(
                    "a primary volume is recognizable at the backup's inferred start",
                ));
            }
            (None, None) => return Err(invalid(format!("unrecognised volume at byte {start}"))),
        };
        let (start, count) = place(&mut free, ss, table, start, bytes)?;
        let kind = match label {
            "FAT12" => 1,
            "FAT16" => 0x0e,
            "FAT32" => 0x0c,
            "NTFS" | "exFAT" => 7,
            "ext2" | "ext3" | "ext4" | "XFS" => 0x83,
            _ => return Err(invalid("unsupported partition type")),
        };
        list.push(Volume {
            start,
            count,
            kind: selection.kind.unwrap_or(kind),
            filesystem: primary.map(|(label, _)| label),
            gpt_type: detected_gpt_type(kind),
            name: label.into(),
            logical: selection.logical,
            active: selection.active,
        });
    }
    Ok(list)
}

// Generate stable, distinct identifiers for the reconstructed image. The GUID
// is serialized using the GPT byte order (the first three fields are LE).
fn identifier(seed: &[u8], index: u32) -> [u8; 16] {
    let mut hash = Sha256::new();
    hash.update(b"rescue-rs/rebuilt-gpt/");
    hash.update(seed);
    hash.update(index.to_le_bytes());
    let mut id: [u8; 16] = hash.finalize()[..16].try_into().unwrap();
    id[7] = (id[7] & 15) | 0x80;
    id[8] = (id[8] & 63) | 128;
    id
}

// Linux filesystem data or Microsoft basic data, for measured volumes.
fn detected_gpt_type(kind: u8) -> [u8; 16] {
    if kind == 0x83 {
        [
            0xaf, 0x3d, 0xc6, 0x0f, 0x83, 0x84, 0x72, 0x47, 0x8e, 0x79, 0x3d, 0x69, 0xd8, 0x47,
            0x7d, 0xe4,
        ]
    } else {
        [
            0xa2, 0xa0, 0xd0, 0xeb, 0xe5, 0xb9, 0x33, 0x44, 0x87, 0xc0, 0x68, 0xb6, 0xb7, 0x26,
            0x99, 0xc7,
        ]
    }
}

fn write_gpt(
    out: &mut tempfile::NamedTempFile,
    volumes: &[Volume],
    ss: u64,
    blocks: u64,
    seed: &[u8],
) -> io::Result<()> {
    let mut entries = vec![0; 16384];
    for (i, v) in volumes.iter().enumerate() {
        let e = &mut entries[128 * i..][..128];
        e[..16].copy_from_slice(&v.gpt_type);
        e[16..32].copy_from_slice(&identifier(seed, 1 + i as u32));
        e[32..40].copy_from_slice(&v.start.to_le_bytes());
        e[40..48].copy_from_slice(&(v.start + v.count - 1).to_le_bytes());
        for (slot, c) in e[56..]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(v.name.encode_utf16())
        {
            slot.copy_from_slice(&c.to_le_bytes());
        }
    }
    let span = entries.len() as u64 / ss;
    for (at, alternate, table) in [(1, blocks - 1, 2), (blocks - 1, 1, blocks - 1 - span)] {
        let mut h = vec![0; ss as usize];
        h[..8].copy_from_slice(b"EFI PART");
        h[8..12].copy_from_slice(&0x10000u32.to_le_bytes());
        h[12..16].copy_from_slice(&92u32.to_le_bytes());
        for (pos, val) in [
            (24, at),
            (32, alternate),
            (40, 2 + span),
            (48, blocks - 2 - span),
            (72, table),
        ] {
            h[pos..pos + 8].copy_from_slice(&val.to_le_bytes());
        }
        h[56..72].copy_from_slice(&identifier(seed, 0));
        h[80..84].copy_from_slice(&128u32.to_le_bytes());
        h[84..88].copy_from_slice(&128u32.to_le_bytes());
        h[88..92].copy_from_slice(&crc32fast::hash(&entries).to_le_bytes());
        let checksum = crc32fast::hash(&h[..92]);
        h[16..20].copy_from_slice(&checksum.to_le_bytes());
        out.seek(SeekFrom::Start(at * ss))?;
        out.write_all(&h)?;
        out.seek(SeekFrom::Start(table * ss))?;
        out.write_all(&entries)?;
    }
    Ok(())
}

// The 32-bit LBAs are authoritative. Populate the legacy CHS fields using
// conventional translated geometry, saturating for unrepresentable LBAs.
fn chs(at: u64) -> [u8; 3] {
    let cyl = at / (255 * 63);
    if cyl > 1023 {
        return [254, 255, 255];
    }
    [
        (at / 63 % 255) as u8,
        (at % 63 + 1) as u8 | ((cyl >> 2) as u8 & 0xc0),
        cyl as u8,
    ]
}

fn dos_entry(e: &mut [u8], kind: u8, start: u64, count: u64, relative_to: u64, active: bool) {
    e[0] = if active { 128 } else { 0 };
    e[1..4].copy_from_slice(&chs(start));
    e[4] = kind;
    e[5..8].copy_from_slice(&chs(start + count - 1));
    e[8..12].copy_from_slice(&((start - relative_to) as u32).to_le_bytes());
    e[12..16].copy_from_slice(&(count as u32).to_le_bytes());
}

struct Patch {
    // Only partition entries and the 55 aa signature. Preserve boot code,
    // disk IDs and all bytes past 512 on larger logical sectors.
    offset: u64,
    bytes: [u8; 66],
}

impl Patch {
    fn new(offset: u64) -> Self {
        let mut bytes = [0; 66];
        bytes[64..].copy_from_slice(&[0x55, 0xaa]);
        Self {
            offset: offset + 446,
            bytes,
        }
    }
}

// Never search arbitrary gaps for somewhere to write. The sector immediately
// before the selected volume must be blank or an EBR for that same range.
fn ebr_available(view: &View<'_>, ss: u64, v: &Volume, old: &[Partition]) -> io::Result<bool> {
    let at = (v.start - 1) * ss;
    if old.iter().any(|p| p.offset <= at && at - p.offset < p.size) {
        return Ok(false);
    }
    let mut sector = vec![0; ss as usize];
    view.read_at(at, &mut sector)?;
    if sector.iter().all(|&b| b == 0) || sector.iter().all(|&b| b == 255) {
        return Ok(true);
    }
    let (ty, start, count) = mbr_entry(&sector[446..462]);
    let (link, next, len) = mbr_entry(&sector[462..478]);
    Ok(sector[510..512] == [0x55, 0xaa]
        && matches!(sector[446], 0 | 0x80)
        && !matches!(ty, 0 | 0xee)
        && !extended(ty)
        && start == 1
        && count == v.count
        && (sector[462..478] == [0; 16]
            || (sector[462] == 0 && extended(link) && next != 0 && len != 0))
        && sector[478..510] == [0; 32])
}

fn mbr_patches(view: &View<'_>, ss: u64, list: &[Volume]) -> io::Result<Vec<Patch>> {
    let mut result = vec![Patch::new(0)];
    let primary = list.iter().filter(|v| !v.logical).count();
    let logical = list.len() - primary;
    // Keep the chain length within the disk reader's traversal bound.
    if primary + usize::from(logical != 0) > 4 || logical > 512 {
        return Err(invalid(
            "MBR allows four primary slots including any extended container, and up to 512 logical volumes",
        ));
    }
    if list.iter().filter(|v| v.active).count() > 1 || list.iter().any(|v| v.active && v.logical) {
        return Err(invalid("only one primary partition may be active"));
    }
    let mut old = Layout::empty(view.len(), ss as u32);
    if logical != 0 {
        mbr(view, ss, &mut old, false, TableUse::Inspect)?;
    }
    let mut group = None;
    let mut slot = 0;
    for (i, v) in list.iter().enumerate() {
        if !v.logical {
            dos_entry(
                &mut result[0].bytes[slot..slot + 16],
                v.kind,
                v.start,
                v.count,
                0,
                v.active,
            );
            slot += 16;
            continue;
        }
        let at = v.start - 1;
        if at == 0
            || (i > 0 && at < list[i - 1].start + list[i - 1].count)
            || !ebr_available(view, ss, v, &old.partitions)?
        {
            return Err(invalid(format!(
                "no safe EBR sector before logical volume at byte {}",
                v.start * ss
            )));
        }
        let base = if let Some(base) = group {
            base
        } else {
            let members = &list[i..i + logical];
            if members.iter().any(|v| !v.logical) {
                return Err(invalid(
                    "a primary partition cannot divide the logical partition chain",
                ));
            }
            let last = &members[logical - 1];
            let count = last.start + last.count - at;
            dos_entry(
                &mut result[0].bytes[slot..slot + 16],
                0x0f,
                at,
                count,
                0,
                false,
            );
            slot += 16;
            group = Some(at);
            at
        };
        let mut patch = Patch::new(at * ss);
        // As in TestDisk's write_all_log_i386, data entries are relative
        // to their own EBR. Type 05 links are relative to the extended base
        // and span the next EBR plus its logical volume.
        dos_entry(&mut patch.bytes[..16], v.kind, v.start, v.count, at, false);
        if let Some(next) = list.get(i + 1).filter(|p| p.logical) {
            dos_entry(
                &mut patch.bytes[16..32],
                5,
                next.start - 1,
                next.count + 1,
                base,
                false,
            );
        }
        result.push(patch);
    }
    Ok(result)
}

/// Create a new disk image with a replacement partition table. Select absolute
/// byte offsets after reviewing a deep scan. This replaces all partition records
/// in the copy, including unselected entries. MBR supports four primaries.
/// See [rebuild_mbr] to explicitly select logical partitions or override types.
/// The source file and existing destinations are never modified.
pub fn rebuild(
    image: &Path,
    destination: &Path,
    sector: u32,
    table: Table,
    offsets: &[u64],
    cancel: &Cancel,
) -> io::Result<()> {
    if offsets.len() > 128 || (table == Table::Mbr && offsets.len() > 4) {
        return Err(invalid(
            "select up to four MBR primaries or 128 GPT partitions",
        ));
    }
    let selections = offsets
        .iter()
        .map(|&offset| MbrPartition {
            offset,
            ..Default::default()
        })
        .collect::<Vec<_>>();
    rebuild_with_backups(image, destination, sector, table, &selections, &[], cancel)
}

/// Reconstruct a DOS table on a fresh whole-image copy. Logical volumes
/// must form a consecutive group in disk order, each with a free preceding
/// sector. At most one primary may be active. See docs/mbr.md.
pub fn rebuild_mbr(
    image: &Path,
    destination: &Path,
    sector: u32,
    volumes: &[MbrPartition],
    cancel: &Cancel,
) -> io::Result<()> {
    rebuild_with_backups(image, destination, sector, Table::Mbr, volumes, &[], cancel)
}

/// Rebuild from primary volume headers and explicitly selected backup records.
/// `records` contains absolute offsets reported by a deep scan for FAT32, exFAT,
/// NTFS or ext2/3/4. Each must validate at a selected start whose primary is lost.
/// This operation replaces only partition metadata on a new image.
pub fn rebuild_with_backups(
    image: &Path,
    destination: &Path,
    sector: u32,
    table: Table,
    selections: &[MbrPartition],
    records: &[u64],
    cancel: &Cancel,
) -> io::Result<()> {
    let ss = sector_size(sector)?;
    if records.len() > selections.len() || records.len() > 515 {
        return Err(invalid("too many backup records"));
    }
    if table == Table::Gpt
        && selections
            .iter()
            .any(|v| v.logical || v.active || v.kind.is_some())
    {
        return Err(invalid("MBR flags cannot be applied to GPT"));
    }
    let snapshot = crate::source::Snapshot::open(image)?;
    let view = View::new(&snapshot.file, 0, snapshot.size, cancel)?;
    let backups = records::validate(&snapshot, records, ss, cancel)?;
    if !backups
        .keys()
        .all(|base| selections.iter().any(|v| v.offset == *base))
    {
        return Err(invalid(
            "backup record does not belong to a selected volume",
        ));
    }
    let list = volumes(&view, selections, ss, table, &backups)?;
    let (out, layout) = prepare(&snapshot, destination, sector, table, &list, cancel)?;
    if !backups.is_empty() {
        let staged = Snapshot::raw(out.path())?;
        if layout
            .partitions
            .iter()
            .any(|p| backups.contains_key(&p.offset) && p.filesystem.is_some())
            || records::validate(&staged, records, ss, cancel)? != backups
        {
            return Err(invalid(
                "backup evidence changed or conflicts with a primary filesystem",
            ));
        }
    }
    crate::filesystem::publish(out, destination, &snapshot, cancel)
}

// Re-measure every selected primary on the pinned image. The interactive
// rebuild API accepts caller-selected subsets and overrides, whereas a
// scripted write must account for the entire deep scan without changes.
pub(crate) fn rebuild_from_scan_in(
    source: &Snapshot,
    destination: &Path,
    table: Table,
    scan: &Layout,
    cancel: &Cancel,
) -> io::Result<()> {
    let ss = sector_size(scan.sector_size)?;
    let view = View::new(&source.file, 0, source.size, cancel)?;
    let selections: Vec<_> = scan
        .partitions
        .iter()
        .enumerate()
        .map(|(i, p)| MbrPartition {
            offset: p.offset,
            // parti386.c:init_structure_i386 marks the first primary active.
            active: table == Table::Mbr && i == 0,
            ..Default::default()
        })
        .collect();
    let list = volumes(&view, &selections, ss, table, &records::Records::new())?;
    if list.iter().zip(&scan.partitions).any(|(v, p)| {
        v.start * ss != p.offset
            || v.count * ss != p.size
            || v.filesystem != p.filesystem.as_deref()
    }) {
        return Err(invalid("volume metadata disagrees with the deep scan"));
    }
    let (out, _) = prepare(source, destination, scan.sector_size, table, &list, cancel)?;
    crate::filesystem::publish(out, destination, source, cancel)
}

fn prepare(
    snapshot: &Snapshot,
    destination: &Path,
    sector: u32,
    table: Table,
    list: &[Volume],
    cancel: &Cancel,
) -> io::Result<(tempfile::NamedTempFile, Layout)> {
    let ss = sector_size(sector)?;
    let view = View::new(&snapshot.file, 0, snapshot.size, cancel)?;
    let blocks = snapshot.size / ss;
    let patches = match table {
        Table::Mbr => mbr_patches(&view, ss, list)?,
        Table::Gpt => {
            let mut mbr = Patch::new(0);
            dos_entry(
                &mut mbr.bytes,
                0xee,
                1,
                (blocks - 1).min(u32::MAX as u64),
                0,
                false,
            );
            // Preserve the existing protective MBR's FF FF FF final CHS.
            mbr.bytes[5..8].fill(0xff);
            vec![mbr]
        }
    };
    snapshot.check()?;
    let mut out = crate::filesystem::stage(destination)?;
    let (digest, copied) = crate::output::copy_hash(view, &mut out)?;
    if copied != snapshot.size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if table == Table::Gpt {
        write_gpt(&mut out, list, ss, blocks, digest.as_bytes())?;
    }
    for patch in &patches {
        if cancel.cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        out.seek(SeekFrom::Start(patch.offset))?;
        out.write_all(&patch.bytes)?;
    }
    out.flush()?;
    let staged = View::new(out.as_file(), 0, out.as_file().metadata()?.len(), cancel)?;
    for patch in &patches {
        let mut record = [0; 66];
        staged.read_at(patch.offset, &mut record)?;
        if record != patch.bytes {
            return Err(invalid("partition entries failed read-back validation"));
        }
    }
    // Compare GPT names before identify() fills empty names from filesystem labels.
    let mut check = tables(&staged, sector, ss, None)?;
    let expected = if table == Table::Gpt { "GPT" } else { "MBR" };
    if check.scheme != expected
        || check.size != snapshot.size
        || !check.warnings.is_empty()
        || check.partitions.len() != list.len()
        || check.partitions.iter().zip(list).any(|(p, v)| {
            p.offset != v.start * ss
                || p.size != v.count * ss
                || match table {
                    Table::Mbr => {
                        p.kind != format!("0x{:02x}", v.kind) || (p.source == "EBR") != v.logical
                    }
                    Table::Gpt => p.kind != guid(&v.gpt_type) || p.name != v.name,
                }
        })
    {
        return Err(invalid("rebuilt table failed read-back validation"));
    }
    identify(&staged, &mut check)?;
    if let Some(warning) = check.warnings.first() {
        return Err(invalid(warning.clone()));
    }
    if check
        .partitions
        .iter()
        .zip(list)
        .any(|(p, v)| v.filesystem.is_some() && p.filesystem.as_deref() != v.filesystem)
    {
        return Err(invalid("rebuilt filesystem failed read-back validation"));
    }
    Ok((out, check))
}
