//! Read-only partition inspection and copy-out recovery. LBAs are converted to
//! checked, half-open byte ranges. Never opens the source with write access.
use crate::{
    Cancel, View,
    boot::discovery::{Placement, Probe},
    invalid,
    source::Snapshot,
};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    io::{self, Seek, SeekFrom, Write},
    path::Path,
};

mod architecture;
mod backup;
mod hfs;
mod legacy;
mod md;

pub(crate) use architecture::choose_in;
pub use architecture::{
    Architecture, Chs, ChsRange, Geometry, default_partition, select_partition,
};
pub(crate) use backup::save_backup_in;
pub use backup::{BackupSummary, backup_index, load_backup, save_backup, save_headers};
pub(crate) use legacy::hfs as hfs_header;

const MAX_PARTS: usize = 4096;
const PROTECTIVE: &str = "protective MBR";
const EXT_CONTAINER: &str = "MBR extended container";
const EXT_LINK: &str = "EBR link";
const WHOLE_IMAGE: &str = "whole image";
const GPT_PRIMARY_LOST: &str = "Primary GPT invalid or missing. Used validated backup GPT.";
const GPT_BACKUP_LOST: &str = "Invalid or missing backup GPT";

// A surviving single GPT copy provides unambiguous bounds. Other table
// warnings require review before using implicit slot-derived repair ranges.
pub(crate) fn check_repair_table(layout: &Layout) -> io::Result<()> {
    if layout.warnings.iter().any(|w| {
        layout.scheme != "GPT" || !matches!(w.as_str(), GPT_PRIMARY_LOST | GPT_BACKUP_LOST)
    }) {
        return Err(invalid(
            "review partition table warnings before selecting a repair volume",
        ));
    }
    Ok(())
}
fn le16(b: &[u8], p: usize) -> u16 {
    u16::from_le_bytes(b[p..p + 2].try_into().unwrap())
}
fn le32(b: &[u8], p: usize) -> u32 {
    u32::from_le_bytes(b[p..p + 4].try_into().unwrap())
}
fn le64(b: &[u8], p: usize) -> u64 {
    u64::from_le_bytes(b[p..p + 8].try_into().unwrap())
}
fn sector_size(bytes: u32) -> io::Result<u64> {
    if !matches!(bytes, 512 | 1024 | 2048 | 4096) {
        return Err(invalid("sector size must be 512, 1024, 2048 or 4096 bytes"));
    }
    Ok(bytes as u64)
}
#[derive(Debug, Serialize, Clone, PartialEq, Eq)]
pub struct Partition {
    /// Original table slot, independent of the sort order. A deep scan
    /// candidate has no slot. PhotoRec reserves 255 for the whole disk.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<u32>,
    pub offset: u64,
    pub size: u64,
    pub kind: String,
    pub name: String,
    pub filesystem: Option<String>,
    pub source: String,
}

impl Partition {
    fn whole(size: u64) -> Self {
        Self {
            order: Some(255),
            offset: 0,
            size,
            kind: "whole".into(),
            name: String::new(),
            filesystem: None,
            source: WHOLE_IMAGE.into(),
        }
    }
}
#[derive(Debug, Serialize, Clone)]
pub struct Layout {
    pub scheme: String,
    pub sector_size: u32,
    pub size: u64,
    pub partitions: Vec<Partition>,
    pub warnings: Vec<String>,
    /// Optional display coordinates, calculated by [Layout::set_geometry].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub geometry: Option<Geometry>,
}

impl Layout {
    fn empty(size: u64, sector_size: u32) -> Self {
        Self {
            scheme: "unknown".into(),
            sector_size,
            size,
            partitions: vec![],
            warnings: vec![],
            geometry: None,
        }
    }
}

struct Gpt {
    header: Vec<u8>,
    entries: Vec<u8>,
    partitions: Vec<Partition>,
}
fn guid(b: &[u8]) -> String {
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{}",
        le32(b, 0),
        le16(b, 4),
        le16(b, 6),
        b[8],
        b[9],
        b[10..16]
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect::<String>()
    )
}
fn gpt(v: &View<'_>, ss: u64, primary: bool) -> io::Result<Option<Gpt>> {
    let blocks = v.len() / ss;
    if blocks < 6 {
        return Ok(None);
    }
    let (at, other, source) = if primary {
        (1, blocks - 1, "primary GPT")
    } else {
        (blocks - 1, 1, "backup GPT")
    };
    let mut h = vec![0; ss as usize];
    v.read_at(at * ss, &mut h)?;
    if &h[..8] != b"EFI PART" {
        return Ok(None);
    }
    let len = le32(&h, 12) as usize;
    if !(92..=h.len()).contains(&len)
        || le64(&h, 24) != at
        || le64(&h, 32) != other
        || le32(&h, 20) != 0
    {
        return Ok(None);
    }
    let expected = le32(&h, 16);
    h[16..20].fill(0);
    if crc32fast::hash(&h[..len]) != expected {
        return Ok(None);
    }
    let (first, last, table) = (le64(&h, 40), le64(&h, 48), le64(&h, 72));
    let (count, width) = (le32(&h, 80) as usize, le32(&h, 84) as usize);
    if !(1..=MAX_PARTS).contains(&count)
        || !(128..=4096).contains(&width)
        || !width.is_power_of_two()
        || first > last
        || last >= blocks - 1
    {
        return Ok(None);
    }
    let bytes = count * width;
    let span = (bytes as u64).div_ceil(ss);
    if first < 2 + span
        || last + span >= blocks - 1
        || table < 2
        || table > blocks - 1 - span
        || (primary && table + span > first)
        || (!primary && table <= last)
    {
        return Ok(None);
    }
    let mut entries = vec![0; bytes];
    v.read_at(table * ss, &mut entries)?;
    if crc32fast::hash(&entries) != le32(&h, 88) {
        return Ok(None);
    }
    let mut partitions = vec![];
    for (slot, e) in entries.chunks_exact(width).enumerate() {
        if e[..16] == [0; 16] {
            continue;
        }
        let (a, b) = (le64(e, 32), le64(e, 40));
        if a < first || b > last || b < a {
            return Ok(None);
        }
        let label = String::from_utf16_lossy(
            &e[56..128]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| le16(p, 0))
                .take_while(|&n| n != 0)
                .collect::<Vec<_>>(),
        );
        partitions.push(Partition {
            order: Some(slot as u32 + 1),
            offset: a * ss,
            size: (b + 1 - a) * ss,
            kind: guid(e),
            name: label.chars().filter(|c| !c.is_control()).collect(),
            filesystem: None,
            source: source.into(),
        });
    }
    partitions.sort_by_key(|p| p.offset);
    if overlaps(&partitions) {
        return Ok(None);
    }
    Ok(Some(Gpt {
        header: h,
        entries,
        partitions,
    }))
}
fn overlaps(ps: &[Partition]) -> bool {
    ps.windows(2).any(|p| p[0].offset + p[0].size > p[1].offset)
}
fn extended(t: u8) -> bool {
    matches!(t, 5 | 15 | 0x85)
}
fn mbr_entry(e: &[u8]) -> (u8, u64, u64) {
    (e[4], le32(e, 8) as u64, le32(e, 12) as u64)
}
fn mbr_part(t: u8, a: u64, n: u64, ss: u64, source: &str, order: usize) -> Partition {
    Partition {
        order: Some(order as u32),
        offset: a * ss,
        size: n * ss,
        kind: format!("0x{t:02x}"),
        source: source.into(),
        name: String::new(),
        filesystem: None,
    }
}

// The flat inspection view omits extended containers. TestDisk backup
// records and PhotoRec command-line selections also need the link entries.
enum TableUse<'a> {
    Inspect,
    Backup(&'a mut Vec<backup::Record>),
    PhotoRec,
}

fn mbr(
    v: &View<'_>,
    ss: u64,
    l: &mut Layout,
    report_protective: bool,
    mut purpose: TableUse<'_>,
) -> io::Result<bool> {
    if v.len() < 512 {
        return Ok(false);
    }
    let mut b = [0; 512];
    v.read_at(0, &mut b)?;
    if b[510..] != [0x55, 0xaa] {
        return Ok(false);
    }
    let mut protective = false;
    let mut logical = 5;
    let containers = matches!(purpose, TableUse::PhotoRec);
    let mut record = |row| {
        if let TableUse::Backup(rows) = &mut purpose {
            rows.push(row);
        }
    };
    for (slot, e) in b[446..510].as_chunks::<16>().0.iter().enumerate() {
        let (kind, start, len) = mbr_entry(e);
        if kind == 0 {
            continue;
        }
        if kind == 0xee {
            protective = true;
            if !report_protective && !containers {
                continue;
            }
        }
        if !matches!(e[0], 0 | 128) || start == 0 || len == 0 || start + len > v.len() / ss {
            l.warnings.push("Ignored invalid MBR entry".into());
            continue;
        }
        // Like TestDisk's Intel view, expose a bounded protective row on
        // request. Keep it out of backup records and filesystem probing.
        if kind == 0xee {
            l.partitions
                .push(mbr_part(kind, start, len, ss, PROTECTIVE, slot + 1));
            continue;
        }
        let status = if extended(kind) {
            'E'
        } else if e[0] == 128 {
            '*'
        } else {
            'P'
        };
        record(backup::Record::new(slot + 1, status, kind, start, len));
        if !extended(kind) {
            l.partitions
                .push(mbr_part(kind, start, len, ss, "MBR", slot + 1));
            continue;
        }
        if containers {
            l.partitions
                .push(mbr_part(kind, start, len, ss, EXT_CONTAINER, slot + 1));
        }
        let mut current = start;
        let mut visited = BTreeSet::new();
        loop {
            if visited.len() >= 512 || !visited.insert(current) {
                l.warnings
                    .push("Cyclic or excessively long EBR chain".into());
                break;
            }
            let mut ebr = [0; 512];
            v.read_at(current * ss, &mut ebr)?;
            if ebr[510..] != [0x55, 0xaa] {
                l.warnings.push("Missing EBR signature".into());
                break;
            }
            let mut next = None;
            let before = logical;
            // TestDisk numbers occupied data slots in on-disk order, even
            // if a damaged entry must be skipped. A link takes the current
            // number without incrementing it (parti386.c).
            for e in ebr[446..510].as_chunks::<16>().0 {
                let (t, rel, n) = mbr_entry(e);
                if t == 0 {
                    continue;
                }
                let order = logical;
                if extended(t) {
                    // Link LBAs are relative to the main container. Validate
                    // the entire span before exposing it to PhotoRec.
                    if visited.contains(&(start + rel)) {
                        l.warnings.push("Cyclic EBR link".into());
                        continue;
                    }
                    if next.is_some() || e[0] != 0 || n == 0 || rel + n > len {
                        l.warnings.push("Invalid EBR link".into());
                        continue;
                    }
                    next = Some(start + rel);
                    record(backup::Record::new(order, 'X', t, start + rel, n));
                    if containers {
                        l.partitions
                            .push(mbr_part(t, start + rel, n, ss, EXT_LINK, order));
                    }
                } else {
                    logical += 1;
                    if t == 0xee
                        || !matches!(e[0], 0 | 128)
                        || rel == 0
                        || n == 0
                        || current + rel + n > start + len
                    {
                        l.warnings.push("Ignored invalid logical partition".into());
                        continue;
                    }
                    record(backup::Record::new(order, 'L', t, current + rel, n));
                    l.partitions
                        .push(mbr_part(t, current + rel, n, ss, "EBR", order));
                }
            }
            if logical - before != 1 {
                l.warnings
                    .push("Expected one logical partition per EBR".into());
            }
            let Some(at) = next else { break };
            current = at;
        }
    }
    if l.partitions.len() > MAX_PARTS {
        return Err(invalid("too many MBR entries"));
    }
    l.partitions.sort_by_key(|p| (p.offset, p.size));
    if !containers && overlaps(&l.partitions) {
        l.warnings.push("Overlapping MBR partitions".into())
    }
    Ok(protective)
}

// A boot sector is evidence of a possible lost volume, not proof of a current one.
pub(crate) fn filesystem(b: &[u8]) -> Option<(&'static str, u64)> {
    if b.len() < 512 {
        return None;
    }
    if b[510..512] == [0x55, 0xaa] {
        let sector = le16(b, 11) as u64;
        let clusters = b[13];
        if &b[3..11] == b"EXFAT   "
            && (9..=12).contains(&b[108])
            && b[109] <= 25 - b[108]
            && le32(b, 92) > 0
            && le32(b, 88) > 0
            && b[110] > 0
        {
            let n = le64(b, 72);
            if n > 24 {
                return Some(("exFAT", n.checked_mul(1 << b[108])?));
            }
        }
        if matches!(sector, 512 | 1024 | 2048 | 4096) && &b[3..11] == b"NTFS    " {
            let per_cluster = match clusters {
                1 | 2 | 4 | 8 | 16 | 32 | 64 | 128 => clusters as u64,
                244..=255 => 1u64 << (256 - u32::from(clusters)),
                _ => return None,
            };
            if le64(b, 40) > 0 && le64(b, 48) > 0 && le64(b, 48) < le64(b, 40) / per_cluster {
                return Some(("NTFS", le64(b, 40).checked_add(1)?.checked_mul(sector)?));
            }
            return None;
        }
        if matches!(sector, 512 | 1024 | 2048 | 4096)
            && clusters.is_power_of_two()
            && le16(b, 14) > 0
            && matches!(b[16], 1 | 2)
            && b[21] >= 0xf0
        {
            let mut total = le16(b, 19) as u64;
            if total == 0 {
                total = le32(b, 32) as u64
            }
            let fat16 = le16(b, 22) as u64;
            let fat = if fat16 == 0 {
                le32(b, 36) as u64
            } else {
                fat16
            };
            let data = (le16(b, 17) as u64 * 32).div_ceil(sector)
                + le16(b, 14) as u64
                + fat * b[16] as u64;
            if fat > 0 && total > data {
                let count = (total - data) / clusters as u64;
                let kind = if fat16 == 0 && le32(b, 44) >= 2 {
                    "FAT32"
                } else if count < 4085 {
                    "FAT12"
                } else {
                    "FAT16"
                };
                return Some((kind, total * sector));
            }
        }
    }
    if b.len() >= 2048
        && le16(b, 1080) == 0xef53
        && le32(b, 1024) > 0
        && le32(b, 1048) <= 6
        && le32(b, 1056) > 0
        && le16(b, 1114) == 0
        && crate::ext::checksum_valid(&b[1024..])
    {
        let flags = le32(b, 1120);
        let mut blocks = le32(b, 1028) as u64;
        if flags & 0x80 != 0 {
            blocks |= (le32(b, 1360) as u64) << 32
        }
        let kind = if flags & 0xc0 != 0 {
            "ext4"
        } else if le32(b, 1116) & 4 != 0 {
            "ext3"
        } else {
            "ext2"
        };
        if blocks > 1 {
            return Some((kind, blocks.checked_mul(1024 << le32(b, 1048))?));
        }
    }
    if &b[..4] == b"XFSB" {
        let block = u32::from_be_bytes(b[4..8].try_into().unwrap());
        let count = u64::from_be_bytes(b[8..16].try_into().unwrap());
        if block.is_power_of_two() && (512..=65536).contains(&block) && count > 1 {
            return Some(("XFS", count.checked_mul(block as u64)?));
        }
    }
    None
}
fn add_candidate(
    l: &mut Layout,
    offset: u64,
    size: u64,
    fs: &str,
    name: String,
    source: String,
) -> io::Result<()> {
    if l.partitions.len() >= MAX_PARTS {
        return Err(invalid("too many volume candidates"));
    }
    let kind = if legacy::header_only(fs) {
        l.warnings.push(format!("{fs} at byte {offset} has no known volume length. The range covers only header metadata."));
        "header"
    } else {
        "candidate"
    };
    l.partitions.push(Partition {
        order: None,
        offset,
        size,
        kind: kind.into(),
        name,
        filesystem: Some(fs.into()),
        source,
    });
    Ok(())
}

// Keep the original table bounds and name when identifying a volume whose
// primary was unreadable. Ignore subsequent copies at the same recovered start.
fn from_backup(
    l: &mut Layout,
    known: &mut BTreeSet<u64>,
    base: u64,
    size: u64,
    fs: &str,
    name: String,
    source: String,
) -> io::Result<()> {
    if known.insert(base) {
        add_candidate(l, base, size, fs, name, source)?;
    } else if let Some(p) = l
        .partitions
        .iter_mut()
        .find(|p| p.offset == base && p.source != PROTECTIVE && p.filesystem.is_none())
        && size <= p.size
    {
        p.filesystem = Some(fs.into());
        if p.name.is_empty() {
            p.name = name;
        }
        p.source.push_str(" + ");
        p.source.push_str(&source);
    }
    Ok(())
}

fn deep_scan(
    snapshot: &Snapshot,
    cancel: &Cancel,
    l: &mut Layout,
    table_md: &BTreeSet<u64>,
) -> io::Result<()> {
    let v = View::new(&snapshot.file, 0, snapshot.size, cancel)?;
    let step = l.sector_size as usize;
    let window = 4 << 20;
    let mut buf = vec![0; window + legacy::LOOKAHEAD];
    let mut replicas = legacy::Replicas::default();
    let mut offset = 0;
    let mut known: BTreeSet<_> = l
        .partitions
        .iter()
        .filter(|p| p.source != PROTECTIVE)
        .map(|p| p.offset)
        .collect();
    // A mirrored filesystem and its MD container may share a starting
    // sector. Keep both hypotheses if there is no surviving table entry.
    let mut members = known.clone();
    while offset < v.len() {
        let n = (v.len() - offset).min(buf.len() as u64) as usize;
        v.read_at(offset, &mut buf[..n])?;
        let mut probes = legacy::Probes::new(n, step as u64);
        let mut boot = Probe::new(snapshot, cancel, step as u64);
        let mut headers = hfs::Probe::new(snapshot, cancel);
        for pos in (0..window.min(n)).step_by(step) {
            let start = offset + pos as u64;
            let b = &buf[pos..n];
            // MD, VMFS and ext records are checked inside the scan window.
            // A 1 KiB ext block group may start at sector + 1024 if the disk
            // uses larger sectors. Examine each eligible location only once.
            for delta in [0, 1024] {
                if delta < step
                    && let Some(sb) = b.get(delta..)
                    && let Some((base, copy)) =
                        crate::ext::backup_superblock(sb, start + delta as u64, v.len())
                    && base.is_multiple_of(step as u64)
                {
                    from_backup(
                        l,
                        &mut known,
                        base,
                        copy.volume_size,
                        &copy.filesystem,
                        copy.label,
                        format!(
                            "{} backup superblock at byte {} (group {})",
                            copy.filesystem, copy.offset, copy.group
                        ),
                    )?;
                }
            }
            if let Some(m) = md::scan(b, &mut probes)
                && !table_md.contains(&start)
                && let Some(at) = start.checked_sub(m.delta)
                && m.size <= v.len() - at
                && members.insert(at)
            {
                add_candidate(l, at, m.size, m.fs, m.name, "volume scan".into())?;
            }
            if let Some(size) = legacy::vmfs(b)
                && let Some(at) = start.checked_sub(legacy::VMFS_AT)
                && size <= v.len() - at
                && known.insert(at)
            {
                add_candidate(l, at, size, "VMFS", String::new(), "volume scan".into())?;
            }
            headers.scan(l, &mut known, start, b)?;
            if let Some((fs, size)) = probes.probe(b)?
                && !matches!(fs, "HFS" | "HFS+" | "HFSX")
            {
                match boot.locate(b, start, fs, size)? {
                    Placement::Backup(base) => from_backup(
                        l,
                        &mut known,
                        base,
                        size,
                        fs,
                        String::new(),
                        format!("{fs} backup boot sector at byte {start}"),
                    )?,
                    Placement::Primary
                        if size <= v.len() - start
                            && !replicas.duplicate(b, start, fs, size)
                            && known.insert(start) =>
                    {
                        add_candidate(
                            l,
                            start,
                            size,
                            fs,
                            legacy::label(fs, b),
                            "volume scan".into(),
                        )?;
                    }
                    _ => (),
                }
            }
        }
        offset += window.min(n) as u64;
    }
    l.partitions.sort_by_key(|p| p.offset);
    if overlaps(&l.partitions) {
        l.warnings
            .push("Some volume candidates overlap. Check their ranges before export.".into())
    }
    Ok(())
}
/// Validate tables and optionally search every sector for surviving volume metadata.
pub fn inspect(image: &Path, sector: u32, deep: bool, cancel: &Cancel) -> io::Result<Layout> {
    inspect_as(image, sector, deep, Architecture::Auto, cancel)
}

/// One selected volume and the image identity observed during inspection.
/// A metadata identity helps detect accidental substitutions. It cannot
/// establish that the bytes of the image or its filesystem stayed intact.
#[derive(Debug, Clone)]
pub struct ScanScope {
    pub(crate) offset: u64,
    pub(crate) size: u64,
    source: String,
}

impl ScanScope {
    pub(crate) fn from_snapshot(image: &Snapshot, p: &Partition) -> io::Result<Self> {
        Ok(Self {
            offset: p.offset,
            size: p.size,
            source: image.identity()?,
        })
    }
    pub(crate) fn check(
        &self,
        image: &Snapshot,
        start: u64,
        end: u64,
        unallocated: bool,
    ) -> io::Result<()> {
        let limit = self
            .offset
            .checked_add(self.size)
            .filter(|n| *n <= image.size);
        if start < self.offset
            || limit.is_none_or(|n| end > n)
            || (unallocated && self.offset != start)
            || self.source != image.identity()?
        {
            return Err(invalid("image or selected volume changed since inspection"));
        }
        Ok(())
    }
}

/// Inspect a disk and return one scan scope per partition, in the same order.
/// Set `Options::scope` when scanning the corresponding offset and length
/// to also constrain filesystem allocation reads to the selected partition.
pub fn inspect_scoped(
    image: &Path,
    sector: u32,
    deep: bool,
    cancel: &Cancel,
) -> io::Result<(Layout, Vec<ScanScope>)> {
    let snapshot = Snapshot::open(image)?;
    let layout = inspect_in(&snapshot, sector, deep, Architecture::Auto, cancel)?;
    let source = snapshot.identity()?;
    let scopes = layout
        .partitions
        .iter()
        .map(|p| ScanScope {
            offset: p.offset,
            size: p.size,
            source: source.clone(),
        })
        .collect();
    snapshot.check()?;
    Ok((layout, scopes))
}

/// Inspect with a specific partition architecture. A missing or invalid forced
/// table yields an unknown scheme and a warning. Deep search remains available
/// even when the selected table is lost. No other table is substituted.
pub fn inspect_as(
    image: &Path,
    sector: u32,
    deep: bool,
    architecture: Architecture,
    cancel: &Cancel,
) -> io::Result<Layout> {
    inspect_in(&Snapshot::open(image)?, sector, deep, architecture, cancel)
}

pub(crate) fn inspect_in(
    snapshot: &Snapshot,
    sector: u32,
    deep: bool,
    architecture: Architecture,
    cancel: &Cancel,
) -> io::Result<Layout> {
    let ss = sector_size(sector)?;
    let view = View::new(&snapshot.file, 0, snapshot.size, cancel)?;
    cancel.check()?;
    let mut l = tables_as(&view, sector, ss, architecture, TableUse::Inspect)?;
    let table_md = identify(&view, &mut l)?;
    if architecture == Architecture::None
        && let Some(p) = l.partitions.first_mut()
        && p.filesystem.is_none()
    {
        architecture::whole_backup(snapshot, cancel, &view, ss, p)?;
    }
    if deep {
        deep_scan(snapshot, cancel, &mut l, &table_md)?
    }
    snapshot.check()?;
    Ok(l)
}

// TestDisk advanced commands select an original data slot. Leave filesystem
// probing to the caller, after restricting the snapshot to that slot.
pub(crate) fn advanced_layout_in(
    snapshot: &Snapshot,
    sector: u32,
    architecture: Architecture,
    cancel: &Cancel,
) -> io::Result<Layout> {
    let view = View::new(&snapshot.file, 0, snapshot.size, cancel)?;
    let mut layout = tables_as(
        &view,
        sector,
        sector_size(sector)?,
        architecture,
        TableUse::Inspect,
    )?;
    layout.partitions.retain(|p| p.source != PROTECTIVE);
    cancel.check()?;
    snapshot.check()?;
    Ok(layout)
}

// Keep the slot, active flag and extended-container records for backup
// consumers without mixing containers into the flat list of data volumes.
fn tables(
    view: &View<'_>,
    sector: u32,
    ss: u64,
    rows: Option<&mut Vec<backup::Record>>,
) -> io::Result<Layout> {
    tables_as(
        view,
        sector,
        ss,
        Architecture::Auto,
        rows.map_or(TableUse::Inspect, TableUse::Backup),
    )
}

fn tables_as(
    view: &View<'_>,
    sector: u32,
    ss: u64,
    arch: Architecture,
    purpose: TableUse<'_>,
) -> io::Result<Layout> {
    let size = view.len();
    let mut l = Layout::empty(size, sector);
    if arch == Architecture::None {
        l.scheme = arch.name().into();
        if size == 0 {
            l.warnings.push("Image is empty".into());
        } else {
            l.partitions.push(Partition::whole(size));
        }
        return Ok(l);
    }
    let (primary, backup) = if arch.accepts(Architecture::Gpt) {
        (gpt(view, ss, true)?, gpt(view, ss, false)?)
    } else {
        (None, None)
    };
    for copy in primary.iter().chain(backup.iter()) {
        if copy.entries.len() < 16384 {
            l.warnings
                .push("GPT entry array is below the 16384-byte UEFI minimum".into());
        }
        if le32(&copy.header, 8) != 0x10000 {
            l.warnings.push("Unrecognized GPT revision".into());
        }
    }
    if let Some(g) = primary {
        l.scheme = "GPT".into();
        if let Some(b) = backup {
            if b.entries != g.entries
                || b.header[40..72] != g.header[40..72]
                || b.header[80..88] != g.header[80..88]
                || b.header[8..16] != g.header[8..16]
            {
                if matches!(purpose, TableUse::Backup(_)) {
                    return Err(invalid("cannot back up divergent valid GPT copies"));
                }
                l.warnings.push("Valid GPT copies disagree".into())
            }
        } else {
            l.warnings.push(GPT_BACKUP_LOST.into())
        }
        l.partitions = g.partitions
    } else if let Some(b) = backup {
        l.scheme = "GPT".into();
        l.warnings.push(GPT_PRIMARY_LOST.into());
        l.partitions = b.partitions;
    } else if arch.accepts(Architecture::Mbr) {
        let forced = arch == Architecture::Mbr;
        let protective = mbr(view, ss, &mut l, forced, purpose)?;
        if protective {
            l.warnings.push(if forced {
                "Protective MBR present. Type 0xee marks GPT protection. Inspect as GPT to check that table.".into()
            } else {
                "Protective MBR present but no valid GPT".into()
            });
        }
        if !l.partitions.is_empty() {
            l.scheme = "MBR".into()
        } else if !protective && !forced {
            legacy::tables(view, &mut l, arch)?;
        }
    } else if arch != Architecture::Gpt {
        legacy::tables(view, &mut l, arch)?;
    }
    if arch != Architecture::Auto && l.scheme == "unknown" {
        l.warnings.push(format!(
            "No valid {} partition table found. Other tables were not checked.",
            arch.name()
        ));
    }
    Ok(l)
}

fn identify(view: &View<'_>, l: &mut Layout) -> io::Result<BTreeSet<u64>> {
    let size = l.size;
    let ss = u64::from(l.sector_size);
    let mut buf = vec![0; legacy::LOOKAHEAD];
    let mut table_md = BTreeSet::new();
    for p in &mut l.partitions {
        if matches!(p.source.as_str(), PROTECTIVE | EXT_CONTAINER | EXT_LINK) {
            continue;
        }
        let b = &mut buf[..p.size.min(legacy::LOOKAHEAD as u64) as usize];
        // Include HPFS superblock magic just beyond the MD 1.2 block.
        let n = b.len().min(8192 + 512);
        view.read_at(p.offset, &mut b[..n])?;
        let mut probes = legacy::Probes::new(b.len(), ss);
        let result = if let Some(m) = md::partition(view, p, &b[..n], &mut probes)? {
            table_md.insert(p.offset + m.delta);
            Some((m.fs, m.size, m.name))
        } else {
            let mut result = probes.probe(&b[..n])?;
            if result.is_none() && n < b.len() {
                view.read_at(p.offset + n as u64, &mut b[n..])?;
                result = probes.probe(b)?;
            }
            if result.is_none() && p.size >= legacy::VMFS_AT + 1024 {
                let mut header = [0; 1024];
                view.read_at(p.offset + legacy::VMFS_AT, &mut header)?;
                result = legacy::vmfs(&header).map(|size| ("VMFS", size));
            }
            result.map(|(fs, length)| (fs, length, legacy::label(fs, b)))
        };
        if let Some((fs, length, name)) = result {
            p.filesystem = Some(fs.into());
            if p.name.is_empty() {
                p.name = name;
            }
            if length > p.size {
                l.warnings.push(format!("{fs} metadata at byte {} reports a volume of {length} bytes, larger than its {}-byte partition", p.offset,p.size));
            }
        } else if l.scheme == "MBR" {
            p.filesystem = legacy::nested(p, b, size, ss);
        }
    }
    Ok(table_md)
}
fn stage(dst: &Path) -> io::Result<tempfile::NamedTempFile> {
    if dst.try_exists()? {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    tempfile::NamedTempFile::new_in(
        dst.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )
}
fn commit(out: tempfile::NamedTempFile, dst: &Path, cancel: &Cancel) -> io::Result<()> {
    out.as_file().sync_all()?;
    if cancel.cancelled() {
        return Err(io::Error::other("cancelled"));
    }
    out.persist_noclobber(dst).map_err(|e| e.error)?;
    Ok(())
}
/// Export a contiguous partition or byte range, returning its SHA-256 digest.
pub fn export(
    image: &Path,
    destination: &Path,
    offset: u64,
    length: u64,
    cancel: &Cancel,
) -> io::Result<String> {
    let snapshot = crate::source::Snapshot::open(image)?;
    export_snapshot(&snapshot, destination, offset, length, cancel)
}
pub(crate) fn export_snapshot(
    snapshot: &crate::source::Snapshot,
    destination: &Path,
    offset: u64,
    length: u64,
    cancel: &Cancel,
) -> io::Result<String> {
    let file = &snapshot.file;
    let view = View::new(file, offset, length, cancel)?;
    if length == 0 || offset + length > snapshot.size {
        return Err(invalid("empty or out-of-bounds export"));
    }
    let mut out = stage(destination)?;
    let (digest, n) = crate::output::copy_hash(view, &mut out)?;
    if n != length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    snapshot.check()?;
    commit(out, destination, cancel)?;
    Ok(digest)
}
/// Rebuild either missing GPT on a fresh image using its verified counterpart.
/// Does not repair a protective MBR, filesystem data or divergent valid GPTs.
pub fn repair_gpt(
    image: &Path,
    destination: &Path,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<()> {
    repair_gpt_in(&Snapshot::open(image)?, destination, sector, cancel)
}

pub(crate) fn repair_gpt_in(
    snapshot: &Snapshot,
    destination: &Path,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<()> {
    let ss = sector_size(sector)?;
    let file = &snapshot.file;
    let size = snapshot.size;
    if !size.is_multiple_of(ss) {
        return Err(invalid("image has a partial final sector"));
    }
    let mut view = View::new(file, 0, size, cancel)?;
    let (source, primary) = match (gpt(&view, ss, true)?, gpt(&view, ss, false)?) {
        (Some(g), None) => (g, false),
        (None, Some(g)) => (g, true),
        (Some(_), Some(_)) => return Err(invalid("both GPT copies validate")),
        _ => return Err(invalid("neither GPT copy validates")),
    };
    if source.entries.len() < 16384 || le32(&source.header, 8) != 0x10000 {
        return Err(invalid(
            "GPT repair requires a version 1.0 donor with at least 16384 bytes of entries",
        ));
    }
    let last = size / ss - 1;
    let span = (source.entries.len() as u64).div_ceil(ss);
    let (at, other, table) = if primary {
        (1, last, 2)
    } else {
        (last, 1, last - span)
    };
    let mut header = source.header;
    header[24..32].copy_from_slice(&at.to_le_bytes());
    header[32..40].copy_from_slice(&other.to_le_bytes());
    header[72..80].copy_from_slice(&table.to_le_bytes());
    let crc = crc32fast::hash(&header[..le32(&header, 12) as usize]);
    header[16..20].copy_from_slice(&crc.to_le_bytes());
    let mut out = crate::filesystem::stage(destination)?;
    if io::copy(&mut view, &mut out)? != size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    out.seek(SeekFrom::Start(ss * at))?;
    out.write_all(&header)?;
    out.seek(SeekFrom::Start(ss * table))?;
    out.write_all(&source.entries)?;
    out.flush()?;
    let check = View::new(out.as_file(), 0, out.as_file().metadata()?.len(), cancel)?;
    let verified = tables(&check, sector, ss, None)?;
    if verified.size != size || verified.scheme != "GPT" || !verified.warnings.is_empty() {
        return Err(io::Error::other("rebuilt GPT failed validation"));
    }
    crate::filesystem::publish(out, destination, snapshot, cancel)
}

mod rebuild;
pub(crate) use rebuild::rebuild_from_scan_in;
pub use rebuild::{
    MbrPartition, Table, layout_from_file, rebuild, rebuild_mbr, rebuild_with_backups,
};

mod mbr_ops;
mod testdisk_boot;
pub(crate) use mbr_ops::{Change as MbrChange, change_copy as change_mbr_in, reject_other_formats};
pub use mbr_ops::{clear_mbr, restore_mbr_code};
