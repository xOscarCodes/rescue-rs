//! TestDisk's ntfs_fix.c compares max(4 records, 1 cluster), then redirects
//! reads to test each candidate. Here both trials use the Rust NTFS reader.
//! Only a structurally damaged target can be replaced, on a staged copy.
use super::{
    Bitmap, Cancel, DATA, LIST, Layout, Record, Snapshot, Stream, View, bad, filesystem, invalid,
    le16, le32, le64, record::NAME, running,
};
use crate::ImageSource;
use serde::Serialize;
use std::{
    io::{self, Seek, SeekFrom, Write},
    path::Path,
};

/// Result of testing the mirrored prefix against the selected NTFS volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MftStatus {
    /// Identical bytes and the metadata checks succeeded.
    Matching,
    /// The mirror can supply a replacement for the primary prefix.
    RepairPrimary,
    /// The primary prefix can supply a replacement for the mirror.
    RepairMirror,
    /// At least one differing record has no clear choice of donor.
    Ambiguous,
    /// Neither complete prefix passed all checks.
    BothInvalid,
}

/// Source evidence, also returned after successful copy repair. Offsets are
/// absolute bytes in the raw media. Record numbers start at zero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MftReport {
    pub status: MftStatus,
    pub primary_offset: u64,
    pub mirror_offset: u64,
    pub record_size: u64,
    pub mirrored_bytes: u64,
    pub differing_records: Vec<u64>,
    pub primary_error: Option<String>,
    pub mirror_error: Option<String>,
}

struct Inspection {
    report: MftReport,
    primary: Vec<u8>,
    mirror: Vec<u8>,
}

// Overlay the same candidate at *both* locations. With a large cluster,
// reads of the root directory or $Bitmap may themselves hit the prefix.
// Never fall back to the other candidate during an independent trial.
struct Trial<'a> {
    source: &'a dyn ImageSource,
    offsets: [u64; 2],
    bytes: &'a [u8],
}

impl ImageSource for Trial<'_> {
    fn read_chunk(&self, pos: u64, dest: &mut [u8]) -> io::Result<usize> {
        let mut n = dest.len();
        for start in self.offsets {
            if pos < start {
                n = (start - pos).min(n as u64) as usize;
            } else if pos - start < self.bytes.len() as u64 {
                let tail = &self.bytes[(pos - start) as usize..];
                n = n.min(tail.len());
                dest[..n].copy_from_slice(&tail[..n]);
                return Ok(n);
            }
        }
        self.source.read_chunk(pos, &mut dest[..n])
    }
}

// The scanner tolerates incomplete volumes. Changing a copy requires two
// corroborating boot headers, a complete volume and non-overlapping extents.
pub(super) fn geometry(disk: &View<'_>, base: u64) -> io::Result<(Layout, u64, u64)> {
    let mut b = [0; 512];
    disk.read_at(0, &mut b)?;
    let g = Layout::from_boot(&b, disk.len())?;
    let sector = u64::from(le16(&b, 11));
    let hidden = u64::from(le32(&b, 28));
    let sectors = le64(&b, 40);
    let index_size = match b[68] {
        1..=127 => g.cluster * u64::from(b[68]),
        240..=247 => 1 << (256 - u32::from(b[68])),
        _ => 0,
    };
    let checksum = le32(&b, 80);
    if !(b[0] == 0xe9 || b[0] == 0xeb && b[2] == 0x90)
        || b[21] != 0xf8
        || le32(&b, 32) != 0
        || !base.is_multiple_of(sector)
        || (base != 0 && hidden != 0 && base / sector != hidden)
        || sectors >= disk.len() / sector
        || g.record < sector
        || b[65..68] != [0; 3]
        || b[69..72] != [0; 3]
        || !(sector..=65536).contains(&index_size)
        || !index_size.is_power_of_two()
        || (checksum != 0
            && checksum
                != (0..80)
                    .step_by(4)
                    .fold(0u32, |sum, i| sum.wrapping_add(le32(&b, i))))
    {
        return Err(bad("invalid NTFS boot parameters or missing final sector"));
    }
    let mut backup = [0; 512];
    disk.read_at(sectors * sector, &mut backup)?;
    if b[..84] != backup[..84] || backup[510..] != [0x55, 0xaa] {
        return Err(bad("NTFS primary and backup boot parameters disagree"));
    }
    let bytes = g.cluster.max(4 * g.record);
    let need = bytes / g.cluster;
    if g.mft.abs_diff(g.mirror) < need
        || [g.mft, g.mirror]
            .iter()
            .any(|&at| at == 0 || at >= g.clusters || g.clusters - at < need)
    {
        return Err(bad("overlapping or out-of-bounds MFT and mirror"));
    }
    Ok((g, sectors * sector, bytes))
}

fn system_file(record: &Record, name: &str, root: u64) -> io::Result<()> {
    if record.deleted
        || record.directory
        || record.base != 0
        || record.seq == 0
        || record.restricted
        || record
            .name()
            .is_none_or(|f| f.name != name || f.parent != root)
    {
        return Err(bad("invalid NTFS system file identity or root reference"));
    }
    Ok(())
}

// The protected header and the physical location of each stream must agree.
// In particular, a readable record zero by itself does not establish that
// the boot header's proposed mirror location belongs to $MFTMirr.
pub(super) fn validate(
    disk: &View<'_>,
    g: Layout,
    prefix: &[u8],
) -> io::Result<(Stream, Bitmap, Bitmap)> {
    let span = prefix.len() as u64;
    let (mft, entries, clusters) = g.bootstrap(disk, g.mft)?;
    if !mft.covers_prefix(g.mft * g.cluster, span) || !entries.check(disk, 0, 8, true)? {
        return Err(bad("incomplete MFT prefix or unallocated system record"));
    }
    let root = g.read_record(disk, &mft, 5)?;
    let root_ref = root.reference();
    if root.deleted
        || !root.directory
        || root.base != 0
        || root.seq == 0
        || !root
            .select(NAME)
            .iter()
            .filter_map(|a| a.value())
            .any(|v| v.len() >= 68 && le64(v, 0) == root_ref && v[64] == 1 && le16(v, 66) == 46)
    {
        return Err(bad("invalid NTFS root directory"));
    }
    system_file(&g.read_record(disk, &mft, 6)?, "$Bitmap", root_ref)?;
    let names = ["$MFT", "$MFTMirr", "$LogFile", "$Volume"];
    for (id, raw) in prefix.chunks_exact(g.record as usize).enumerate() {
        let record = Record::for_repair(raw, id as u64)?;
        if !entries.check(disk, id as u64, 1, !record.deleted)? {
            return Err(bad("mirrored FILE record disagrees with the MFT bitmap"));
        }
        if id < names.len() {
            system_file(&record, names[id], root_ref)?;
            if record.select(0x10).len() != 1 {
                return Err(bad("missing or duplicate standard information"));
            }
        }
        if id == 3 {
            let info = record.select(0x70);
            if info.len() != 1
                || info[0]
                    .value()
                    .is_none_or(|v| v.len() < 12 || v[8] != 3 || v[9] > 1)
            {
                return Err(bad("missing or unsupported NTFS volume information"));
            }
        }
    }

    let stream = |id, name| -> io::Result<Stream> {
        let mut record = g.read_record(disk, &mft, id)?;
        g.extend(disk, &mut record, Some(&mft), Some((&entries, &clusters)))?;
        system_file(&record, name, root_ref)?;
        let data = Stream::metadata(g, record.select(DATA), false)?;
        if data.first_byte().is_none()
            || data.size == 0
            || !data.allocated_as(disk, &clusters, true)?
            || data.overlaps(&mft)
            || data.overlaps(entries.stream())
            || data.overlaps(clusters.stream())
        {
            return Err(bad("invalid or overlapping NTFS system data"));
        }
        Ok(data)
    };
    let mirror = stream(1, "$MFTMirr")?;
    let log = stream(2, "$LogFile")?;
    let boot = stream(7, "$Boot")?;
    if mirror.size != span
        || !mirror.covers_prefix(g.mirror * g.cluster, span)
        || !boot.covers_prefix(0, 512)
        || mirror.overlaps(&log)
        || mirror.overlaps(&boot)
        || log.overlaps(&boot)
    {
        return Err(bad(
            "MFT mirror mapping, boot data or log allocation disagrees",
        ));
    }
    Ok((mft, entries, clusters))
}

// A failed volume-level trial can also mean an unsupported layout or a stale
// copy. Do not replace any differing, plausibly intact FILE record merely
// because a *different* record is torn or an allocation check failed.
fn damaged(g: Layout, id: u64, raw: &[u8]) -> bool {
    let Ok(record) = Record::for_repair(raw, id) else {
        return true;
    };
    if id >= 4 {
        return false;
    }
    if record.deleted || record.directory || record.base != 0 || record.seq == 0 {
        return true;
    }
    if id < 2 && record.select(LIST).is_empty() {
        let data = record.select(DATA);
        // Never infer damage from an unsupported attribute flag.
        if data.iter().all(|a| a.flags == 0) {
            // A different but valid mapping can be evidence of another
            // generation of the volume. A malformed runlist is stronger.
            return Stream::metadata(g, data, false).is_err();
        }
    }
    false
}

fn inspect(
    source: &dyn ImageSource,
    size: u64,
    base: u64,
    cancel: &Cancel,
) -> io::Result<Inspection> {
    let len = size
        .checked_sub(base)
        .ok_or_else(|| invalid("partition outside image"))?;
    let disk = View::new(source, base, len, cancel)?;
    let (g, volume_len, span) = geometry(&disk, base)?;
    let primary_offset = base + g.mft * g.cluster;
    let mirror_offset = base + g.mirror * g.cluster;
    let mut primary = vec![0; span as usize];
    let mut mirror = vec![0; span as usize];
    disk.read_at(primary_offset - base, &mut primary)?;
    disk.read_at(mirror_offset - base, &mut mirror)?;
    let step = g.record as usize;
    let differing_records: Vec<_> = primary
        .chunks_exact(step)
        .zip(mirror.chunks_exact(step))
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(id, _)| id as u64)
        .collect();
    let trial = |bytes: &[u8]| -> io::Result<Option<String>> {
        let trial = Trial {
            source,
            offsets: [primary_offset, mirror_offset],
            bytes,
        };
        let disk = View::new(&trial, base, volume_len, cancel)?;
        match validate(&disk, g, bytes) {
            Ok(_) => Ok(None),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => Ok(Some(e.to_string())),
            Err(e) => Err(e),
        }
    };
    let primary_error = trial(&primary)?;
    let mirror_error = if differing_records.is_empty() {
        primary_error.clone()
    } else {
        trial(&mirror)?
    };
    let unusable = |bytes: &[u8]| {
        differing_records.iter().all(|&id| {
            let start = id as usize * step;
            damaged(g, id, &bytes[start..start + step])
        })
    };
    let status = match (&primary_error, &mirror_error) {
        (None, None) if differing_records.is_empty() => MftStatus::Matching,
        (Some(_), Some(_)) => MftStatus::BothInvalid,
        (Some(_), None) if unusable(&primary) => MftStatus::RepairPrimary,
        (None, Some(_)) if unusable(&mirror) => MftStatus::RepairMirror,
        _ => MftStatus::Ambiguous,
    };
    running(cancel)?;
    Ok(Inspection {
        report: MftReport {
            status,
            primary_offset,
            mirror_offset,
            record_size: g.record,
            mirrored_bytes: span,
            differing_records,
            primary_error,
            mirror_error,
        },
        primary,
        mirror,
    })
}

/// Compare $MFT with $MFTMirr at an NTFS volume's absolute byte offset.
/// Geometry, source I/O and cancellation errors are returned separately from
/// corruption of one or both prefixes.
pub fn check_mft(image: &Path, base: u64, cancel: &Cancel) -> io::Result<MftReport> {
    check_bounded(image, base, None, cancel)
}

/// Compare both prefixes without probing beyond a selected partition.
pub fn check_mft_in(
    image: &Path,
    base: u64,
    length: u64,
    cancel: &Cancel,
) -> io::Result<MftReport> {
    check_bounded(image, base, Some(length), cancel)
}

fn end_of_selection(size: u64, base: u64, length: Option<u64>) -> io::Result<u64> {
    match length {
        None => Ok(size),
        Some(n) => base
            .checked_add(n)
            .filter(|&end| end <= size)
            .ok_or_else(|| invalid("selected NTFS partition exceeds image")),
    }
}
fn check_bounded(
    image: &Path,
    base: u64,
    length: Option<u64>,
    cancel: &Cancel,
) -> io::Result<MftReport> {
    let snapshot = Snapshot::open(image)?;
    let end = end_of_selection(snapshot.size, base, length)?;
    let result = inspect(&snapshot.file, end, base, cancel)?;
    snapshot.check()?;
    Ok(result.report)
}

/// Restore a uniquely damaged prefix in a fresh *whole-image* raw copy.
/// Returns the pre-repair report after both staged prefixes verify.
pub fn repair_mft(
    image: &Path,
    destination: &Path,
    base: u64,
    cancel: &Cancel,
) -> io::Result<MftReport> {
    repair_mft_from(&Snapshot::open(image)?, destination, base, None, cancel)
}

/// Confine validation and restoration to the selected partition. Bytes
/// outside the selection are still copied unchanged to the new raw image.
pub fn repair_mft_in(
    image: &Path,
    destination: &Path,
    base: u64,
    length: u64,
    cancel: &Cancel,
) -> io::Result<MftReport> {
    repair_mft_from(
        &Snapshot::open(image)?,
        destination,
        base,
        Some(length),
        cancel,
    )
}

pub(crate) fn repair_mft_from(
    snapshot: &Snapshot,
    destination: &Path,
    base: u64,
    length: Option<u64>,
    cancel: &Cancel,
) -> io::Result<MftReport> {
    let end = end_of_selection(snapshot.size, base, length)?;
    let inspection = inspect(&snapshot.file, end, base, cancel)?;
    let r = inspection.report;
    let (at, target, donor) = match r.status {
        MftStatus::RepairPrimary => (r.primary_offset, &inspection.primary, &inspection.mirror),
        MftStatus::RepairMirror => (r.mirror_offset, &inspection.mirror, &inspection.primary),
        MftStatus::Matching => return Err(invalid("MFT and mirror already match")),
        MftStatus::BothInvalid => return Err(invalid("neither MFT prefix validates")),
        MftStatus::Ambiguous => return Err(invalid("no unambiguous MFT repair direction")),
    };
    snapshot.check()?;
    let mut output = filesystem::stage(destination)?;
    let view = View::new(&snapshot.file, 0, snapshot.size, cancel)?;
    let mut input = io::BufReader::with_capacity(256 * 1024, view);
    if io::copy(&mut input, &mut output)? != snapshot.size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    // The bytes about to be replaced must still match the failed trial.
    // File length and mtime alone may miss a concurrent in-place change.
    let mut before = vec![0; target.len()];
    View::new(output.as_file(), at, r.mirrored_bytes, cancel)?.read_at(0, &mut before)?;
    if before != *target {
        return Err(io::Error::other("MFT changed during image copy"));
    }
    output.seek(SeekFrom::Start(at))?;
    output.write_all(donor)?;
    output.as_file().sync_all()?;
    let staged = inspect(output.as_file(), end, base, cancel)?;
    if output.as_file().metadata()?.len() != snapshot.size
        || staged.report.status != MftStatus::Matching
        || staged.report.primary_offset != r.primary_offset
        || staged.report.mirror_offset != r.mirror_offset
        || staged.report.record_size != r.record_size
        || staged.primary != *donor
    {
        return Err(io::Error::other(
            "staged MFT and mirror failed read-back validation",
        ));
    }
    filesystem::publish(output, destination, snapshot, cancel)?;
    Ok(r)
}
