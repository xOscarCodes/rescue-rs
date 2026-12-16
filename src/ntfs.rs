//! NTFS file listing, export and master file table repair on new image copies.
//!
//! See docs/ntfs.md for deleted-file evidence, docs/mft.md for mirror checks
//! and docs/ntfs-rebuild.md for boot reconstruction.
use crate::{Cancel, View, filesystem, invalid, source::Snapshot};
use record::{Attribute, BITMAP, DATA, FileName, Key, LIST, NUMBER, Record, label};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    path::Path,
};
use stream::{Bitmap, Stream};

mod lznt1;
mod mft;
pub(crate) use mft::repair_mft_from;
pub use mft::{MftReport, MftStatus, check_mft, check_mft_in, repair_mft, repair_mft_in};
mod rebuild;
pub(crate) use rebuild::rebuild_boot_in;
pub use rebuild::{BootReport, inspect_boot_rebuild, rebuild_boot};
mod record;
mod stream;
#[cfg(test)]
mod tests;

/// A file, directory, or alternate data stream. The path is an untrusted display hint.
#[derive(Serialize, Debug, Clone)]
pub struct Entry {
    /// MFT record number, with the stream ordinal in the high 32 bits.
    pub id: u64,
    pub path: String,
    pub size: u64,
    pub deleted: bool,
    pub directory: bool,
    /// The metadata and allocation checks passed. The content can still be damaged.
    pub recoverable: bool,
    /// Potentially available clusters, rounded down. Only assessed for deleted streams.
    pub recoverable_percent: Option<u8>,
    /// Initialized logical bytes that would need replacing due to cluster reuse.
    pub lost_bytes: Option<u64>,
}

/// Evidence for a deleted stream exported with permission to zero reused clusters.
#[derive(Serialize, Debug, Clone)]
pub struct PartialReport {
    pub id: u64,
    pub size: u64,
    /// Cluster-based potential, including sparse holes.
    pub recoverable_percent: u8,
    /// Replacement zeros excluding sparse holes, uninitialized tails and slack.
    pub lost_bytes: u64,
    /// SHA-256 of the published bytes, including any replacement zeros.
    pub sha256: String,
}

#[derive(Clone, Copy)]
struct Potential {
    percent: u8,
    lost_bytes: u64,
}

impl Potential {
    const FULL: Self = Self {
        percent: 100,
        lost_bytes: 0,
    };
}

#[derive(Clone, Copy)]
enum Policy {
    Strict,
    DeletedWithZeros,
}

fn bad(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

// Callers first validate the minimum header size of each on-disk structure.
fn le16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
}
fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}
fn le64(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

// Corrupt individual records can be skipped. Never swallow source read or cancellation errors.
fn optional<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => Ok(None),
        Err(e) => Err(e),
    }
}

fn running(cancel: &Cancel) -> io::Result<()> {
    if cancel.cancelled() {
        return Err(io::Error::other("cancelled"));
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Layout {
    cluster: u64,
    clusters: u64,
    record: u64,
    mft: u64,
    mirror: u64,
}

impl Layout {
    fn read(disk: &View<'_>) -> io::Result<Self> {
        let mut b = [0; 512];
        disk.read_at(0, &mut b)?;
        Self::from_boot(&b, disk.len())
    }

    fn from_boot(b: &[u8; 512], available: u64) -> io::Result<Self> {
        let sector = le16(b, 11) as u64;
        if &b[3..11] != b"NTFS    "
            || b[510..] != [0x55, 0xaa]
            || !matches!(sector, 512 | 1024 | 2048 | 4096)
            || b[14..21] != [0; 7]
            || le16(b, 22) != 0
        {
            return Err(bad("invalid NTFS boot sector"));
        }
        let sectors = le64(b, 40);
        let per_cluster = match b[13] {
            1 | 2 | 4 | 8 | 16 | 32 | 64 | 128 => b[13] as u64,
            244..=255 => 1 << (256 - b[13] as u32),
            _ => return Err(bad("invalid NTFS cluster size")),
        };
        let cluster = per_cluster * sector;
        let clusters = sectors / per_cluster;
        let record = match b[64] {
            1..=127 => cluster * b[64] as u64,
            240..=247 => 1 << (256 - b[64] as u32),
            _ => return Err(bad("invalid FILE record size")),
        };
        let mft = le64(b, 48);
        let mirror = le64(b, 56);
        if sectors > available / sector
            || cluster > 2 * 1024 * 1024
            || !record.is_power_of_two()
            || !(512..=65536).contains(&record)
            || mft == 0
            || mft >= clusters
        {
            return Err(bad("invalid NTFS geometry or truncated image"));
        }
        Ok(Self {
            cluster,
            clusters,
            record,
            mft,
            mirror,
        })
    }

    fn read_record(self, disk: &View<'_>, mft: &Stream, id: u64) -> io::Result<Record> {
        if id >= mft.size / self.record {
            return Err(bad("record outside the MFT"));
        }
        let mut buf = vec![0; self.record as usize];
        mft.read(disk, id * self.record, &mut buf)?;
        Record::decode(buf, id)
    }

    // Resolve only references actually present in the validated attribute list.
    // References to $MFT data extents are ordered by VCN for bootstrap reads.
    fn extend(
        self,
        disk: &View<'_>,
        record: &mut Record,
        mft: Option<&Stream>,
        bits: Option<(&Bitmap, &Bitmap)>,
    ) -> io::Result<()> {
        let lists = record.select(LIST);
        if lists.is_empty() {
            return Ok(());
        }
        let list = Stream::metadata(self, lists, false)?;
        if list.size > 256 * 1024 || list.size == 0 {
            return Err(bad("invalid NTFS attribute list size"));
        }
        if let Some((_, clusters)) = bits
            && !list.allocated_as(disk, clusters, !record.deleted)?
        {
            return Err(bad("allocation mismatch in attribute list"));
        }
        let mut bytes = vec![0; list.size as usize];
        list.read(disk, 0, &mut bytes)?;
        let mut refs = record::references(&bytes)?;
        refs.sort_by_key(|(key, _)| (key.ty != DATA || !key.name.is_empty(), key.vcn));
        let mut expected = BTreeSet::new();
        let mut seen = BTreeMap::from([(record.number, record.reference())]);
        for (key, reference) in refs {
            let owner = key.owner;
            if !expected.insert(key) {
                return Err(bad("duplicate NTFS attribute reference"));
            }
            if let Some(&known) = seen.get(&owner) {
                if reference != known {
                    return Err(bad("mismatched NTFS reference sequence"));
                }
                continue;
            }
            if seen.len() > 128 || (seen.len() as u64 + 1) * self.record > 2 << 20 {
                return Err(bad("too many NTFS extension records"));
            }
            let bootstrap;
            let table = if let Some(table) = mft {
                table
            } else {
                bootstrap = Stream::metadata(self, record.select(DATA), true)?;
                &bootstrap
            };
            let mut ext = self.read_record(disk, table, owner)?;
            if ext.base != record.reference()
                || ext.reference() != reference
                || ext.deleted != record.deleted
                || !ext.select(LIST).is_empty()
            {
                return Err(bad("stale NTFS extension record"));
            }
            if let Some((entries, _)) = bits
                && !entries.check(disk, owner, 1, !record.deleted)?
            {
                return Err(bad("extension allocation mismatch"));
            }
            seen.insert(owner, reference);
            record.attrs.append(&mut ext.attrs);
            record.restricted |= ext.restricted;
        }
        for a in &record.attrs {
            if a.ty != LIST && !expected.remove(&Key::of(a)) {
                return Err(bad("unlisted NTFS attribute"));
            }
        }
        if !expected.is_empty() {
            return Err(bad("missing NTFS attribute extent"));
        }
        Ok(())
    }

    fn bootstrap(self, disk: &View<'_>, location: u64) -> io::Result<(Stream, Bitmap, Bitmap)> {
        if location == 0
            || location >= self.clusters
            || self.record > (self.clusters - location) * self.cluster
        {
            return Err(bad("invalid MFT location"));
        }
        let mut buf = vec![0; self.record as usize];
        disk.read_at(location * self.cluster, &mut buf)?;
        let mut root = Record::decode(buf, 0)?;
        if root.deleted || root.base != 0 || root.directory {
            return Err(bad("invalid MFT base record"));
        }
        self.extend(disk, &mut root, None, None)?;
        let table = Stream::metadata(self, root.select(DATA), false)?;
        let records = table.size / self.record;
        if table.first_byte() != Some(self.mft * self.cluster)
            || !table.size.is_multiple_of(self.record)
            || !(16..=u32::MAX as u64).contains(&records)
        {
            return Err(bad("invalid MFT stream geometry"));
        }
        let entries = Bitmap::new(Stream::metadata(self, root.select(BITMAP), false)?, records)?;
        let mut map = self.read_record(disk, &table, 6)?;
        if map.deleted
            || map.base != 0
            || map.directory
            || !entries.check(disk, 0, 1, true)?
            || !entries.check(disk, 6, 1, true)?
        {
            return Err(bad("inconsistent MFT allocation metadata"));
        }
        self.extend(disk, &mut map, Some(&table), None)?;
        let clusters = Bitmap::new(
            Stream::metadata(self, map.select(DATA), false)?,
            self.clusters,
        )?;
        if !clusters.check(disk, 0, 1, true)? {
            return Err(bad("NTFS boot cluster marked free"));
        }
        if table.overlaps(entries.stream())
            || table.overlaps(clusters.stream())
            || entries.stream().overlaps(clusters.stream())
        {
            return Err(bad("overlapping NTFS allocation metadata"));
        }
        for meta in [&root, &map] {
            for attr in &meta.attrs {
                if !entries.check(disk, attr.owner, 1, true)? {
                    return Err(bad("unallocated NTFS metadata record"));
                }
            }
            let parts = meta.select(LIST);
            if !parts.is_empty()
                && !Stream::metadata(self, parts, false)?.allocated_as(disk, &clusters, true)?
            {
                return Err(bad("unallocated NTFS attribute list"));
            }
        }
        for stream in [&table, entries.stream(), clusters.stream()] {
            if !stream.allocated_as(disk, &clusters, true)? {
                return Err(bad("unallocated NTFS metadata clusters"));
            }
        }
        Ok((table, entries, clusters))
    }
}

struct Volume<'a> {
    disk: View<'a>,
    layout: Layout,
    mft: Stream,
    entries: Bitmap,
    clusters: Bitmap,
    parents: BTreeMap<u64, Option<(u16, FileName)>>,
}

impl<'a> Volume<'a> {
    fn open(snapshot: &'a Snapshot, base: u64, cancel: &'a Cancel) -> io::Result<Self> {
        let length = snapshot
            .size
            .checked_sub(base)
            .ok_or_else(|| invalid("partition outside image"))?;
        let g = Layout::read(&View::new(&snapshot.file, base, length, cancel)?)?;
        let disk = View::new(snapshot.original(), base, length, cancel)?;
        let (mft, entries, clusters) = match g.bootstrap(&disk, g.mft) {
            Ok(result) => result,
            Err(primary) if primary.kind() == io::ErrorKind::InvalidData => {
                let Some(result) = optional(g.bootstrap(&disk, g.mirror))? else {
                    return Err(primary);
                };
                result
            }
            Err(e) => return Err(e),
        };
        Ok(Self {
            disk,
            layout: g,
            mft,
            entries,
            clusters,
            parents: BTreeMap::new(),
        })
    }

    fn record(&self, id: u64) -> io::Result<Record> {
        let mut record = self.layout.read_record(&self.disk, &self.mft, id)?;
        if record.base != 0 {
            return Err(bad("extension record, not a base record"));
        }
        self.layout.extend(
            &self.disk,
            &mut record,
            Some(&self.mft),
            Some((&self.entries, &self.clusters)),
        )?;
        Ok(record)
    }

    fn path(&mut self, leaf: FileName) -> io::Result<String> {
        let mut parent = leaf.parent;
        let mut count = leaf.name.len();
        let mut parts = vec![leaf.name];
        let mut seen = BTreeSet::new();
        while parent & NUMBER != 5 {
            let id = parent & NUMBER;
            if self.parents.len() >= 8192 {
                self.parents.clear();
            }
            if !self.parents.contains_key(&id) {
                let name = optional(self.record(id))?
                    .filter(|r| r.directory)
                    .and_then(|r| r.name().map(|n| (r.seq, n)));
                self.parents.insert(id, name);
            }
            let dir = self.parents.get(&id).and_then(Option::as_ref);
            if let Some((seq, name)) = dir
                && parent >> 48 == *seq as u64
                && parts.len() < 128
                && count + name.name.len() < 16384
                && seen.insert(id)
            {
                count += name.name.len();
                parts.push(name.name.clone());
                parent = name.parent;
            } else {
                parts.push(format!("[orphan-{id}]"));
                break;
            }
        }
        parts.reverse();
        Ok(format!("/{}", parts.join("/")))
    }

    fn checked(
        &self,
        record: &Record,
        parts: Vec<&Attribute>,
        policy: Policy,
    ) -> io::Result<(Stream, Potential)> {
        if record.restricted
            || !self
                .entries
                .check(&self.disk, record.number, 1, !record.deleted)?
        {
            return Err(bad("protected file or inconsistent MFT allocation"));
        }
        let mut data = Stream::decode(self.layout, parts, false)?;
        if data.size > 1 << 40 {
            return Err(bad("NTFS export exceeds 1 TiB limit"));
        }
        if data.overlaps(&self.mft)
            || data.overlaps(self.entries.stream())
            || data.overlaps(self.clusters.stream())
        {
            return Err(bad("NTFS file overlaps allocation metadata"));
        }
        let potential = match policy {
            Policy::Strict => {
                if !data.allocated_as(&self.disk, &self.clusters, !record.deleted)? {
                    return Err(bad("NTFS clusters already reused or allocation mismatch"));
                }
                Potential::FULL
            }
            Policy::DeletedWithZeros => {
                if !record.deleted {
                    return Err(invalid("partial recovery requires a deleted NTFS stream"));
                }
                data.mask_reused(&self.disk, &self.clusters, self.layout.cluster)?
            }
        };
        Ok((data, potential))
    }
}

// Group by raw UTF-16 before decoding display labels. Always reserve ordinal zero
// for the unnamed stream, even if it is absent (e.g. a directory).
fn streams(record: &Record) -> BTreeMap<&[u8], Vec<&Attribute>> {
    let mut groups = BTreeMap::<&[u8], Vec<_>>::from([(&[][..], vec![])]);
    for a in &record.attrs {
        if a.ty == DATA {
            groups.entry(&a.name).or_default().push(a);
        }
    }
    groups
}

/// Visit live and deleted entries in MFT order, skipping the reserved system records.
pub fn list(image: &Path, base: u64, cancel: &Cancel, visit: impl FnMut(Entry)) -> io::Result<()> {
    list_in(&Snapshot::open(image)?, base, cancel, visit)
}

pub(crate) fn list_in(
    snapshot: &Snapshot,
    base: u64,
    cancel: &Cancel,
    mut visit: impl FnMut(Entry),
) -> io::Result<()> {
    let mut v = Volume::open(snapshot, base, cancel)?;
    for number in 16..v.mft.size / v.layout.record {
        let Some(record) = optional(v.record(number))? else {
            continue;
        };
        let Some(name) = record.name() else {
            continue;
        };
        let path = v.path(name)?;
        for (ordinal, (suffix, parts)) in streams(&record).into_iter().enumerate() {
            running(cancel)?;
            let directory = record.directory && ordinal == 0;
            let size = if directory {
                0
            } else {
                parts.iter().find(|a| a.vcn() == 0).map_or(0, |a| a.size())
            };
            let policy = if record.deleted {
                Policy::DeletedWithZeros
            } else {
                Policy::Strict
            };
            let potential = if directory {
                None
            } else {
                optional(v.checked(&record, parts, policy))?.map(|(_, p)| p)
            };
            let deleted = potential.filter(|_| record.deleted);
            visit(Entry {
                id: number | (ordinal as u64) << 32,
                path: if ordinal == 0 {
                    path.clone()
                } else {
                    format!("{path}:{}", label(suffix))
                },
                deleted: record.deleted,
                directory,
                size,
                recoverable: potential.is_some_and(|p| p.percent == 100),
                recoverable_percent: deleted.map(|p| p.percent),
                lost_bytes: deleted.map(|p| p.lost_bytes),
            });
        }
    }
    running(cancel)?;
    snapshot.check()
}

/// Revalidate one stream and publish it without replacing an existing destination.
/// Returns the lowercase hexadecimal SHA-256 of the exported logical bytes.
pub fn recover(
    image: &Path,
    base: u64,
    id: u64,
    destination: &Path,
    cancel: &Cancel,
) -> io::Result<String> {
    recover_in(&Snapshot::open(image)?, base, id, destination, cancel)
}

pub(crate) fn recover_in(
    snapshot: &Snapshot,
    base: u64,
    id: u64,
    destination: &Path,
    cancel: &Cancel,
) -> io::Result<String> {
    export(snapshot, base, id, destination, cancel, Policy::Strict).map(|r| r.sha256)
}

/// Export one deleted stream, filling reused clusters with zeros without reading them.
/// Refuses streams with zero percent potential or partially reused compressed data.
pub fn recover_partial(
    image: &Path,
    base: u64,
    id: u64,
    destination: &Path,
    cancel: &Cancel,
) -> io::Result<PartialReport> {
    recover_partial_in(&Snapshot::open(image)?, base, id, destination, cancel)
}

pub(crate) fn recover_partial_in(
    snapshot: &Snapshot,
    base: u64,
    id: u64,
    destination: &Path,
    cancel: &Cancel,
) -> io::Result<PartialReport> {
    export(
        snapshot,
        base,
        id,
        destination,
        cancel,
        Policy::DeletedWithZeros,
    )
}

fn export(
    snapshot: &Snapshot,
    base: u64,
    id: u64,
    destination: &Path,
    cancel: &Cancel,
    policy: Policy,
) -> io::Result<PartialReport> {
    let v = Volume::open(snapshot, base, cancel)?;
    let number = id & u32::MAX as u64;
    let ordinal = (id >> 32) as usize;
    if number < 16 {
        return Err(invalid("reserved NTFS record"));
    }
    let record = v.record(number)?;
    if record.name().is_none() || (record.directory && ordinal == 0) {
        return Err(invalid("unnamed NTFS record or directory"));
    }
    let (_, parts) = streams(&record)
        .into_iter()
        .nth(ordinal)
        .ok_or_else(|| invalid("NTFS stream not found"))?;
    let (stream, potential) = v.checked(&record, parts, policy)?;
    if potential.percent == 0 {
        return Err(bad("zero percent NTFS recovery potential"));
    }
    let mut output = filesystem::stage(destination)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0; stream.block_size()];
    let mut pos = 0;
    while pos < stream.size {
        running(cancel)?;
        let len = (stream.size - pos).min(buf.len() as u64) as usize;
        stream.read(&v.disk, pos, &mut buf[..len])?;
        hash.update(&buf[..len]);
        output.write_all(&buf[..len])?;
        pos += len as u64;
    }
    filesystem::publish(output, destination, snapshot, cancel)?;
    Ok(PartialReport {
        id,
        size: stream.size,
        recoverable_percent: potential.percent,
        lost_bytes: potential.lost_bytes,
        sha256: format!("{:x}", hash.finalize()),
    })
}

/// Report maximal unallocated cluster runs in disk order. The callback receives
/// an absolute byte offset and length. Only complete clusters are considered.
pub fn free_ranges(
    image: &Path,
    base: u64,
    cancel: &Cancel,
    visit: impl FnMut(u64, u64) -> io::Result<()>,
) -> io::Result<()> {
    free_ranges_in(&Snapshot::open(image)?, base, cancel, visit)
}

pub(crate) fn free_ranges_in(
    snapshot: &Snapshot,
    base: u64,
    cancel: &Cancel,
    mut visit: impl FnMut(u64, u64) -> io::Result<()>,
) -> io::Result<()> {
    let v = Volume::open(snapshot, base, cancel)?;
    let g = v.layout;
    let mut emit = |first: u64, end: u64| {
        running(cancel)?;
        visit(base + first * g.cluster, (end - first) * g.cluster)
    };
    let mut buf = vec![0; 16 * 1024];
    let mut pos = 0u64;
    let mut open = None;
    while pos < g.clusters {
        running(cancel)?;
        let n = (g.clusters - pos).div_ceil(8).min(buf.len() as u64) as usize;
        v.clusters.stream().read(&v.disk, pos / 8, &mut buf[..n])?;
        for &byte in &buf[..n] {
            let count = 8.min(g.clusters - pos);
            match byte {
                0 => {
                    open.get_or_insert(pos);
                }
                255 => {
                    if let Some(first) = open.take() {
                        emit(first, pos)?;
                    }
                }
                _ => {
                    for bit in 0..count {
                        if byte & (1 << bit) == 0 {
                            open.get_or_insert(pos + bit);
                        } else if let Some(first) = open.take() {
                            emit(first, pos + bit)?;
                        }
                    }
                }
            }
            pos += count;
        }
    }
    if let Some(first) = open {
        emit(first, pos)?;
    }
    running(cancel)?;
    snapshot.check()
}
