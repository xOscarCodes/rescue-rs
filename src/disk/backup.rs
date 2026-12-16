//! TestDisk backup.log and header.log formats (savehdr.c). A loaded log
//! supplies candidate ranges only. Never use its contents as a write plan.
use super::{
    Gpt, Layout, MAX_PARTS, Partition, identify, le32, le64, overlaps, sector_size, tables,
};
use crate::{Cancel, View, filesystem, invalid, source::Snapshot};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

// TestDisk's partition_load reads one 5120-byte buffer and reserves a NUL.
const TESTDISK_LIMIT: usize = 5120;
const LOG_LIMIT: u64 = 8 << 20;
const HEADER_BYTES: usize = 256 * 512;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct BackupSummary {
    /// One-based index in file order.
    pub entry: usize,
    /// Unix timestamp in seconds from the log.
    pub timestamp: u64,
    pub description: String,
    /// Includes any extended partition and EBR link rows.
    pub partitions: usize,
}

struct Set {
    summary: BackupSummary,
    rows: Vec<Record>,
}

// Text record units are logical sectors. Keep the unit conversion at the
// boundary with the image reader to handle 4Kn and untrusted decimal fields.
#[derive(Clone, Copy)]
pub(super) struct Record {
    order: usize,
    status: char,
    id: u8,
    start: u64,
    count: u64,
}

impl Record {
    pub(super) fn new(order: usize, status: char, id: u8, start: u64, count: u64) -> Self {
        Self {
            order,
            status,
            id,
            start,
            count,
        }
    }

    fn range(self, ss: u64, size: u64) -> io::Result<(u64, u64)> {
        let sectors = size / ss;
        if self.start >= sectors || self.count == 0 || self.count > sectors - self.start {
            return Err(invalid("partition backup range outside image"));
        }
        Ok((self.start * ss, self.count * ss))
    }

    fn container(self) -> bool {
        matches!(self.status, 'E' | 'X')
    }

    fn parse(line: &str) -> Option<Self> {
        fn number(s: &str) -> Option<u64> {
            let n = s.trim();
            if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            n.parse().ok()
        }
        let (order, row) = line.split_once(':')?;
        let order = number(order)?;
        let mut fields = row.split(',').map(str::trim);
        let start = number(fields.next()?.strip_prefix("start=")?)?;
        let count = number(fields.next()?.strip_prefix("size=")?)?;
        let id = fields.next()?.strip_prefix("Id=")?.trim();
        let status = fields.next()?;
        if order > 99
            || count == 0
            || start.checked_add(count).is_none()
            || id.len() != 2
            || !id.bytes().all(|b| b.is_ascii_hexdigit())
            || !matches!(status, "P" | "*" | "E" | "X" | "L" | "D")
            || fields.next().is_some()
        {
            return None;
        }
        Some(Self::new(
            order as usize,
            status.chars().next()?,
            u8::from_str_radix(id, 16).ok()?,
            start,
            count,
        ))
    }
}

fn parse(backup: &Snapshot, cancel: &Cancel) -> io::Result<Vec<Set>> {
    if backup.size == 0 || backup.size > LOG_LIMIT {
        return Err(invalid(
            "expected a nonempty TestDisk backup.log up to 8 MiB",
        ));
    }
    let mut data = vec![0; backup.size as usize];
    View::new(&backup.file, 0, backup.size, cancel)?.read_at(0, &mut data)?;
    let mut sets: Vec<Set> = vec![];
    let mut total = 0;
    for (line_no, bytes) in data.split(|&b| b == b'\n').enumerate() {
        if cancel.cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        let malformed = || {
            invalid(format!(
                "invalid TestDisk partition log at line {}",
                line_no + 1
            ))
        };
        let bytes = bytes.strip_suffix(b"\r").unwrap_or(bytes);
        if bytes.is_empty() {
            continue;
        }
        if bytes.len() > 4096 || bytes.contains(&0) {
            return Err(malformed());
        }
        if let Some(header) = bytes.strip_prefix(b"#") {
            if sets.len() >= MAX_PARTS {
                return Err(invalid("too many partition backup sets"));
            }
            // TestDisk can write the descriptor in the machine's local encoding.
            let text = String::from_utf8_lossy(header);
            let (epoch, description) = text.split_once(' ').ok_or_else(malformed)?;
            if epoch.is_empty() || !epoch.bytes().all(|b| b.is_ascii_digit()) {
                return Err(malformed());
            }
            let description = description
                .chars()
                .map(|c| {
                    if filesystem::unsafe_label_char(c) && !matches!(c, '/' | '\\') {
                        '�'
                    } else {
                        c
                    }
                })
                .collect();
            sets.push(Set {
                summary: BackupSummary {
                    entry: sets.len() + 1,
                    timestamp: epoch.parse().map_err(|_| malformed())?,
                    description,
                    partitions: 0,
                },
                rows: vec![],
            });
        } else {
            let set = sets.last_mut().ok_or_else(malformed)?;
            if set.rows.len() >= MAX_PARTS || total >= 65536 {
                return Err(invalid("too many partition backup rows"));
            }
            let row = std::str::from_utf8(bytes)
                .ok()
                .and_then(Record::parse)
                .ok_or_else(malformed)?;
            set.rows.push(row);
            set.summary.partitions += 1;
            total += 1;
        }
    }
    if sets.is_empty() {
        return Err(invalid("no TestDisk partition backup sets"));
    }
    backup.check()?;
    Ok(sets)
}

/// Read all timestamped partition sets from a TestDisk backup.log.
pub fn backup_index(backup: &Path, cancel: &Cancel) -> io::Result<Vec<BackupSummary>> {
    Ok(parse(&Snapshot::open(backup)?, cancel)?
        .into_iter()
        .map(|s| s.summary)
        .collect())
}

/// Merge one saved set with the current table for inspection. Returns a
/// read-only candidate layout. No table is installed on either file.
pub fn load_backup(
    image: &Path,
    backup: &Path,
    sector: u32,
    entry: usize,
    cancel: &Cancel,
) -> io::Result<Layout> {
    let ss = sector_size(sector)?;
    let log = Snapshot::open(backup)?;
    let set = parse(&log, cancel)?
        .into_iter()
        .find(|s| s.summary.entry == entry)
        .ok_or_else(|| invalid("unknown backup entry, entries start at 1"))?;
    if let Some(unit) = set
        .summary
        .description
        .strip_prefix("rescue-rs ")
        .and_then(|s| s.split_once("-byte sectors ").map(|p| p.0))
        && unit.parse::<u32>().ok() != Some(sector)
    {
        return Err(invalid("sector size differs from saved partition log"));
    }
    let snapshot = Snapshot::open(image)?;
    let view = View::new(&snapshot.file, 0, snapshot.size, cancel)?;
    let mut layout = tables(&view, sector, ss, None)?;
    let mut index: BTreeMap<_, _> = layout
        .partitions
        .iter()
        .enumerate()
        .map(|(i, p)| ((p.offset, p.size), i))
        .collect();
    let mut matched = BTreeSet::new();
    let mut containers = 0;
    for row in set.rows {
        let (offset, size) = row.range(ss, snapshot.size)?;
        if row.container() {
            containers += 1;
            continue;
        }
        let source = format!(
            "backup {entry} order {} {} Id={:02X}",
            row.order, row.status, row.id
        );
        let kind = format!("0x{:02x}", row.id);
        if let Some(&i) = index.get(&(offset, size)) {
            let p = &mut layout.partitions[i];
            if row.id != 0 && p.kind.starts_with("0x") && p.kind != kind {
                layout.warnings.push(format!(
                    "Conflicting partition types at byte {offset}, {} and {kind}",
                    p.kind
                ));
            }
            if matched.insert(i) {
                p.source.push_str(" + ");
                p.source.push_str(&source);
            } else {
                layout
                    .warnings
                    .push(format!("Repeated backup range at byte {offset}"));
            }
            continue;
        }
        if layout.partitions.len() >= MAX_PARTS {
            return Err(invalid("combined partition layout exceeds limit"));
        }
        let i = layout.partitions.len();
        index.insert((offset, size), i);
        matched.insert(i);
        layout.partitions.push(Partition {
            offset,
            size,
            kind,
            source,
            name: String::new(),
            filesystem: None,
        });
    }
    if matched.is_empty() {
        return Err(invalid("selected backup has no data partitions"));
    }
    layout.partitions.sort_by_key(|p| p.offset);
    layout.warnings.push(format!(
        "Backup {entry} supplies candidate ranges in {sector}-byte sectors. Verify disk identity and boundaries before export."
    ));
    if containers > 0 {
        layout.warnings.push(format!(
            "Omitted {containers} extended container or link rows from the data volumes."
        ));
    }
    if overlaps(&layout.partitions) {
        layout
            .warnings
            .push("Overlapping candidates in merged partition layout".into());
    }
    identify(&view, &mut layout)?;
    log.check()?;
    snapshot.check()?;
    Ok(layout)
}

// Called only with a fully validated GPT. Preserve the original slot even
// when partition starts are out of table order. TestDisk has no GPT byte ID.
pub(super) fn gpt_slots(g: &Gpt, rows: &mut Vec<Record>) {
    let width = le32(&g.header, 84) as usize;
    for (slot, e) in g.entries.chunks_exact(width).enumerate() {
        if e[..16] != [0; 16] {
            let start = le64(e, 32);
            rows.push(Record::new(
                slot + 1,
                'P',
                0,
                start,
                le64(e, 40) + 1 - start,
            ));
        }
    }
}

fn apple_id(p: &Partition) -> u8 {
    match p.kind.as_str() {
        "Apple_Driver43" => 1,
        "Apple_Driver_ATA" => 2,
        "Apple_Driver_IOKit" => 3,
        "Apple_Free" => 4,
        "Apple_FWDriver" => 5,
        "Apple_partition_map" => 6,
        "Apple_Patches" => 7,
        "Apple_Bootstrap" => 9,
        "Apple_Driver" => 10,
        "Apple_MFS" => 11,
        "Apple_PRODOS" => 12,
        "DOS_FAT_32" => 13,
        "Apple_Scratch" => 0x82,
        "Apple_UNIX_SVR2" if p.name.eq_ignore_ascii_case("swap") => 0x82,
        "Apple_UNIX_SVR2" => 0x83,
        "Apple_HFS" => 0xaf,
        "Be_BFS" => 0xeb,
        _ => 8,
    }
}

fn records(view: &View<'_>, sector: u32, ss: u64) -> io::Result<(String, Vec<Record>)> {
    let mut rows = vec![];
    let layout = tables(view, sector, ss, Some(&mut rows))?;
    if layout.partitions.is_empty() {
        return Err(invalid("no data partitions to save"));
    }
    if layout.scheme == "MBR" && !layout.warnings.is_empty() {
        return Err(invalid("incomplete, inconsistent or ambiguous MBR"));
    }
    if !matches!(layout.scheme.as_str(), "MBR" | "GPT") {
        rows.clear();
        for (i, p) in layout.partitions.iter().enumerate() {
            if !p.offset.is_multiple_of(ss) || !p.size.is_multiple_of(ss) {
                return Err(invalid("partition not aligned to the selected sector size"));
            }
            let id = if layout.scheme == "APM" {
                apple_id(p)
            } else {
                p.kind
                    .strip_prefix("0x")
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
                    .unwrap_or(0)
            };
            let order = match layout.scheme.as_str() {
                "Sun" | "Solaris VTOC" => p
                    .name
                    .strip_prefix('s')
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(i),
                "BSD" => usize::from(p.name.as_bytes()[0] - b'a'),
                _ => i + 1,
            };
            rows.push(Record::new(order, 'P', id, p.offset / ss, p.size / ss));
        }
    }
    for row in &rows {
        row.range(ss, view.len())?;
    }
    rows.sort_by_key(|r| r.start);
    if layout.scheme == "MBR" {
        let mut end = 0;
        let mut container = None;
        for row in &rows {
            let last = row.start + row.count;
            if matches!(row.status, 'X' | 'L') {
                if !container.is_some_and(|(lo, hi)| row.start > lo && last <= hi) {
                    return Err(invalid("EBR entry outside extended partition"));
                }
            } else {
                if row.start < end {
                    return Err(invalid("overlapping primary or extended partitions"));
                }
                end = last;
                if row.status == 'E' {
                    container = Some((row.start, last));
                }
            }
        }
    }
    let description = format!(
        "rescue-rs {sector}-byte sectors {} {} bytes",
        layout.scheme,
        view.len()
    );
    Ok((description, rows))
}

/// Save a new, TestDisk-compatible text partition log and return its SHA-256.
pub fn save_backup(
    image: &Path,
    destination: &Path,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<String> {
    let ss = sector_size(sector)?;
    let snapshot = Snapshot::open(image)?;
    let view = View::new(&snapshot.file, 0, snapshot.size, cancel)?;
    let (description, rows) = records(&view, sector, ss)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_secs();
    let mut log = vec![];
    writeln!(log, "#{stamp} {description}")?;
    for r in rows {
        if r.start > 9_999_999_999 || r.count > 9_999_999_999 {
            return Err(invalid(
                "TestDisk decimal partition fields exceed ten digits",
            ));
        }
        let order = if r.order < 100 { r.order } else { 0 };
        writeln!(
            log,
            "{order:2} : start={:9}, size={:9}, Id={:02X}, {}",
            r.start, r.count, r.id, r.status
        )?;
    }
    if log.len() >= TESTDISK_LIMIT {
        return Err(invalid(
            "partition log exceeds TestDisk's 5120-byte input buffer",
        ));
    }
    let mut out = filesystem::stage(destination)?;
    out.write_all(&log)?;
    filesystem::publish(out, destination, &snapshot, cancel)?;
    Ok(format!("{:x}", Sha256::digest(&log)))
}

fn chs(lba: u64) -> (u64, u64, u64) {
    (lba / (255 * 63), lba / 63 % 255, lba % 63 + 1)
}

/// Save TestDisk header.log records to a fresh file. Each contains a 512-byte
/// description followed by 128 KiB of actual partition data. Returns SHA-256.
pub fn save_headers(
    image: &Path,
    destination: &Path,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<String> {
    let ss = sector_size(sector)?;
    let snapshot = Snapshot::open(image)?;
    let view = View::new(&snapshot.file, 0, snapshot.size, cancel)?;
    let (description, rows) = records(&view, sector, ss)?;
    let mut out = filesystem::stage(destination)?;
    let mut hash = Sha256::new();
    let mut data = vec![0; HEADER_BYTES];
    for r in rows.into_iter().filter(|r| !r.container()) {
        let (offset, size) = r.range(ss, snapshot.size)?;
        if size < HEADER_BYTES as u64 {
            return Err(invalid("partition shorter than a 128 KiB TestDisk header"));
        }
        let (a, b, c) = chs(r.start);
        let (x, y, z) = chs(r.start + r.count - 1);
        let text = format!(
            "{description} CHS 255/63\n{:2} {} Sys={:02X} {a:5} {b:3} {c:2} {x:5} {y:3} {z:2} {:10}\n",
            r.order, r.status, r.id, r.count
        );
        let mut header = [0; 512];
        header[..text.len()].copy_from_slice(text.as_bytes());
        view.read_at(offset, &mut data)?;
        out.write_all(&header)?;
        out.write_all(&data)?;
        hash.update(header);
        hash.update(&data);
    }
    filesystem::publish(out, destination, &snapshot, cancel)?;
    Ok(format!("{:x}", hash.finalize()))
}
