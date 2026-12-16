//! Recover two lost NTFS boot headers from independent on-disk FILE records.
//! See TestDisk's ntfs_adv.c, read_mft_info and rebuild_NTFS_BS. The caller
//! supplies the exact volume range and logical sector size. Never infer those
//! from a cluster count, which does not include partial trailing clusters.
use super::{
    Bitmap, Cancel, DATA, Layout, Record, Snapshot, Stream, View, bad, filesystem, invalid, le16,
    le32, le64, mft, running,
};
use serde::Serialize;
use std::{
    io::{self, Seek, SeekFrom, Write},
    path::Path,
};

/// Inferred NTFS layout. Offsets are absolute bytes in the raw image.
/// A lost serial is left zero. This operation does not recreate boot code.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BootReport {
    pub primary_offset: u64,
    pub backup_offset: u64,
    pub mft_offset: u64,
    pub mirror_offset: u64,
    pub sector_size: u32,
    pub cluster_size: u64,
    pub record_size: u64,
    pub index_size: u64,
    pub serial_preserved: bool,
}

type Header = [u8; 512];

struct Plan {
    report: BootReport,
    layout: Layout,
    original: [Header; 2],
    replacement: [Header; 2],
}

// An initialized, non-sparse $MFTMirr stream gives a second constraint
// on cluster size besides the physical location of the first $MFT run.
fn candidate(raw: &[u8], at: u64, volume: u64, sector: u64) -> Option<Layout> {
    let record = raw.len() as u64 / 2;
    let a = Record::for_repair(&raw[..record as usize], 0).ok()?;
    let b = Record::for_repair(&raw[record as usize..], 1).ok()?;
    for (file, name) in [(&a, "$MFT"), (&b, "$MFTMirr")] {
        if file.deleted || file.directory || file.base != 0 || file.name()?.name != name {
            return None;
        }
    }
    for shift in 0..=12 {
        let cluster = sector << shift;
        if cluster > 2 << 20 {
            break;
        }
        let mut g = Layout {
            cluster,
            clusters: volume / cluster,
            record,
            mft: at / cluster,
            mirror: 0,
        };
        if !at.is_multiple_of(cluster) || g.clusters == 0 {
            continue;
        }
        let Ok(mirror) = Stream::metadata(g, b.select(DATA), false) else {
            continue;
        };
        let Some(start) = mirror.first_byte() else {
            continue;
        };
        let span = cluster.max(4 * record);
        if start == 0
            || start.abs_diff(at) < span
            || mirror.size != span
            || !mirror.covers_prefix(start, span)
        {
            continue;
        }
        g.mirror = start / cluster;
        if let Ok(table) = Stream::metadata(g, a.select(DATA), true)
            && table.covers_prefix(at, span)
        {
            return Some(g);
        }
    }
    None
}

// Search every aligned offset. A hit at the mirror cannot masquerade as a
// primary because record zero must map the physical sector where we found it.
fn discover(disk: &View<'_>, sector: u64) -> io::Result<Layout> {
    let mut window = vec![0; 1 << 20];
    let mut pair = Vec::new();
    let mut found = None;
    let mut budget = 128u64 << 20;
    let end = disk.len() - sector;
    let mut offset = sector;
    while offset < end {
        let n = (end - offset).min(window.len() as u64) as usize;
        disk.read_at(offset, &mut window[..n])?;
        for (i, b) in window[..n].chunks_exact(sector as usize).enumerate() {
            if &b[..4] != b"FILE"
                || le16(b, 22) != 1
                || le64(b, 32) != 0
                || (le16(b, 4) >= 48 && le32(b, 44) != 0)
            {
                continue;
            }
            let at = offset + i as u64 * sector;
            let record = u64::from(le32(b, 28));
            if !(sector..=65536).contains(&record)
                || !record.is_power_of_two()
                || 2 * record > end - at
            {
                continue;
            }
            budget = budget
                .checked_sub(2 * record)
                .ok_or_else(|| bad("excessive NTFS bootstrap candidates"))?;
            pair.resize((2 * record) as usize, 0);
            disk.read_at(at, &mut pair)?;
            if let Some(g) = candidate(&pair, at, end, sector)
                && found.replace(g).is_some()
            {
                return Err(bad("multiple plausible NTFS table locations"));
            }
        }
        offset += n as u64;
    }
    found.ok_or_else(|| bad("no self-consistent NTFS master file table found"))
}

// Check the root's named $I30 index and its first entry before trusting its
// declared block size. A nonresident index must also supply the referenced
// protected INDX block at the declared granularity.
fn index_size(
    disk: &View<'_>,
    g: Layout,
    root: &Record,
    sector: u64,
    clusters: &Bitmap,
) -> io::Result<u64> {
    let attrs = |ty| {
        root.attrs
            .iter()
            .filter(|a| a.ty == ty && a.name == b"$\0I\0\x33\0\x30\0")
            .collect::<Vec<_>>()
    };
    let index = attrs(0x90);
    if index.len() != 1 {
        return Err(bad("missing or duplicate NTFS root index"));
    }
    let v = index[0]
        .value()
        .filter(|v| v.len() >= 48)
        .ok_or_else(|| bad("invalid NTFS root index"))?;
    let size = u64::from(le32(v, 8));
    let start = le32(v, 16) as usize;
    let used = le32(v, 20) as usize;
    let capacity = le32(v, 24) as usize;
    let unit = if size >= g.cluster { g.cluster } else { 512 };
    if le32(v, 0) != 0x30
        || le32(v, 4) != 1
        || !(sector..=65536).contains(&size)
        || !size.is_power_of_two()
        || u64::from(v[12]) * unit != size
        || start < 16
        || !start.is_multiple_of(8)
        || capacity > v.len() - 16
        || used > capacity
        || start > used
        || used - start < 16
        || v[28] > 1
    {
        return Err(bad("inconsistent NTFS root index geometry"));
    }
    let first = &v[16 + start..16 + used];
    let bytes = le16(first, 8) as usize;
    let key = le16(first, 10) as usize;
    let flags = le16(first, 12);
    let branch = flags & 1 != 0;
    let header = if branch { 24 } else { 16 };
    if bytes < header
        || !bytes.is_multiple_of(8)
        || bytes > first.len()
        || key > bytes - header
        || flags > 3
        || branch != (v[28] == 1)
        || (flags & 2 == 0 && (key < 66 || le64(first, 16) != root.reference()))
        || (flags & 2 != 0 && (!branch || key != 0))
    {
        return Err(bad("invalid NTFS root index entry"));
    }
    if branch {
        let child = le64(first, bytes - 8);
        let pos = child
            .checked_mul(unit)
            .filter(|v| v.is_multiple_of(size))
            .ok_or_else(|| bad("invalid NTFS index child offset"))?;
        let data = Stream::metadata(g, attrs(0xa0), false)?;
        if data.first_byte().is_none() || !data.allocated_as(disk, clusters, true)? {
            return Err(bad("unallocated NTFS directory index"));
        }
        let mut block = vec![0; size as usize];
        data.read(disk, pos, &mut block)?;
        let usa = le16(&block, 4) as usize;
        let count = le16(&block, 6) as usize;
        if &block[..4] != b"INDX"
            || le64(&block, 16) != child
            || usa < 40
            || !usa.is_multiple_of(2)
            || count != 1 + block.len() / 512
            || usa + 2 * count > 510
            || !(1..0xffff).contains(&le16(&block, usa))
            || (1..count).any(|i| le16(&block, 512 * i - 2) != le16(&block, usa))
        {
            return Err(bad("corrupt NTFS directory index block"));
        }
    }
    Ok(size)
}

fn verify(disk: &View<'_>, g: Layout, sector: u64) -> io::Result<u64> {
    let span = g.cluster.max(4 * g.record);
    let mut primary = vec![0; span as usize];
    let mut mirror = vec![0; span as usize];
    disk.read_at(g.mft * g.cluster, &mut primary)?;
    disk.read_at(g.mirror * g.cluster, &mut mirror)?;
    if primary != mirror {
        return Err(bad(
            "MFT and mirror differ, cannot reconstruct boot sectors",
        ));
    }
    let (mft, entries, clusters) = mft::validate(disk, g, &primary)?;
    let mut raw = vec![0; g.record as usize];
    mft.read(disk, 5 * g.record, &mut raw)?;
    let root = Record::for_repair(&raw, 5)?;
    // $Bad is a sparse map spanning every complete cluster. Its logical
    // length corroborates the volume end independently of the boot record.
    let badclus = g.read_record(disk, &mft, 8)?;
    let mut bad_streams = badclus
        .attrs
        .iter()
        .filter(|a| a.ty == DATA && a.name == b"$\0B\0a\0d\0" && a.vcn() == 0);
    if !entries.check(disk, 8, 1, true)?
        || badclus.deleted
        || badclus.directory
        || badclus.base != 0
        || badclus
            .name()
            .is_none_or(|f| f.name != "$BadClus" || f.parent != root.reference())
        || bad_streams.next().is_none_or(|a| {
            a.value().is_some()
                || a.size() != g.cluster * g.clusters
                || le64(&a.raw, 40) != a.size()
                || le64(&a.raw, 56) > a.size()
        })
        || bad_streams.next().is_some()
    {
        return Err(bad(
            "NTFS $BadClus does not confirm the selected volume length",
        ));
    }
    index_size(disk, g, &root, sector, &clusters)
}

fn header_bytes(size: u64, cluster: u64) -> u8 {
    if size >= cluster && size / cluster < 128 {
        (size / cluster) as u8
    } else {
        (256 - size.trailing_zeros()) as u8
    }
}

// Preserve each sector's own boot code. Never transplant code from the
// opposite end of a volume or invent a serial number for a wiped volume.
fn header_pair(disk: &View<'_>, base: u64, sector: u64) -> io::Result<([Header; 2], u64)> {
    let mut headers = [[0; 512]; 2];
    disk.read_at(0, &mut headers[0])?;
    disk.read_at(disk.len() - sector, &mut headers[1])?;
    let mut front = [0; 2048];
    let mut next = [0; 8];
    disk.read_at(0, &mut front)?;
    disk.read_at(sector, &mut next)?;
    if &next == b"EFI PART"
        || crate::disk::filesystem(&front).is_some_and(|(name, _)| name != "NTFS")
    {
        return Err(bad(
            "another filesystem or partition table occupies the selected volume",
        ));
    }
    let mut serial = 0;
    for b in &headers {
        if b.iter().all(|&x| x == 0) || b.iter().all(|&x| x == 255) {
            continue;
        }
        let ss = u64::from(le16(b, 11));
        let hidden = u64::from(le32(b, 28));
        let sectors = le64(b, 40);
        if &b[3..11] != b"NTFS    "
            || (ss != 0 && ss != sector)
            || (base != 0 && hidden != 0 && hidden != base / sector)
            || (sectors != 0 && sectors != disk.len() / sector - 1)
        {
            return Err(bad("conflicting or unrelated volume boot header"));
        }
        if Layout::from_boot(b, disk.len()).is_ok() {
            return Err(invalid(
                "an NTFS boot record survives, use boot repair instead",
            ));
        }
        let id = le64(b, 72);
        if id != 0 && id != u64::MAX {
            if serial != 0 && serial != id {
                return Err(bad("conflicting NTFS volume serial numbers"));
            }
            serial = id;
        }
    }
    Ok((headers, serial))
}

fn plan(
    snapshot: &Snapshot,
    base: u64,
    length: u64,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<Plan> {
    let ss = u64::from(sector);
    if !matches!(sector, 512 | 1024 | 2048 | 4096)
        || !base.is_multiple_of(ss)
        || !length.is_multiple_of(ss)
        || length < 24 * ss
        || base
            .checked_add(length)
            .is_none_or(|end| end > snapshot.size)
    {
        return Err(invalid(
            "expected an aligned, complete NTFS volume including its final sector",
        ));
    }
    let disk = View::new(&snapshot.file, base, length, cancel)?;
    let (original, serial) = header_pair(&disk, base, ss)?;
    let layout = discover(&disk, ss)?;
    let index = verify(&disk, layout, ss)?;
    let report = BootReport {
        primary_offset: base,
        backup_offset: base + length - ss,
        mft_offset: base + layout.mft * layout.cluster,
        mirror_offset: base + layout.mirror * layout.cluster,
        sector_size: sector,
        cluster_size: layout.cluster,
        record_size: layout.record,
        index_size: index,
        serial_preserved: serial != 0,
    };
    let mut replacement = original;
    let spc = layout.cluster / ss;
    // The legacy offset field has only 32 bits. Zero leaves it unspecified
    // for large GPT positions that cannot be represented by this field.
    let hidden = u32::try_from(base / ss).unwrap_or(0);
    for b in &mut replacement {
        b[..84].fill(0);
        b[..11].copy_from_slice(b"\xeb\x52\x90NTFS    ");
        b[11..13].copy_from_slice(&(sector as u16).to_le_bytes());
        b[13] = if spc <= 128 {
            spc as u8
        } else {
            (256 - spc.trailing_zeros()) as u8
        };
        b[21] = 0xf8;
        b[28..32].copy_from_slice(&hidden.to_le_bytes());
        b[36..40].copy_from_slice(&[0x80, 0, 0x80, 0]);
        b[40..48].copy_from_slice(&(length / ss - 1).to_le_bytes());
        b[48..56].copy_from_slice(&layout.mft.to_le_bytes());
        b[56..64].copy_from_slice(&layout.mirror.to_le_bytes());
        b[64] = header_bytes(layout.record, layout.cluster);
        b[68] = header_bytes(index, layout.cluster);
        b[72..80].copy_from_slice(&serial.to_le_bytes());
        b[510..512].copy_from_slice(&[0x55, 0xaa]);
        if Layout::from_boot(b, length)? != layout {
            return Err(bad("rebuilt boot parameters failed validation"));
        }
    }
    running(cancel)?;
    snapshot.check()?;
    Ok(Plan {
        report,
        layout,
        original,
        replacement,
    })
}

/// Preview a reconstruction without creating any files. Supply the exact
/// volume length in bytes, including the NTFS backup sector.
pub fn inspect_boot_rebuild(
    image: &Path,
    base: u64,
    length: u64,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<BootReport> {
    Ok(plan(&Snapshot::open(image)?, base, length, sector, cancel)?.report)
}

/// Reconstruct both missing boot headers on a new whole-image raw copy.
/// The requested exact volume range is in bytes. Boot code is not regenerated.
pub fn rebuild_boot(
    image: &Path,
    destination: &Path,
    base: u64,
    length: u64,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<BootReport> {
    rebuild_boot_in(
        &Snapshot::open(image)?,
        destination,
        base,
        length,
        sector,
        cancel,
    )
}

pub(crate) fn rebuild_boot_in(
    snapshot: &Snapshot,
    destination: &Path,
    base: u64,
    length: u64,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<BootReport> {
    let p = plan(snapshot, base, length, sector, cancel)?;
    let mut out = filesystem::stage(destination)?;
    let input = View::new(&snapshot.file, 0, snapshot.size, cancel)?;
    let mut reader = io::BufReader::with_capacity(256 * 1024, input);
    if io::copy(&mut reader, &mut out)? != snapshot.size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let positions = [p.report.primary_offset, p.report.backup_offset];
    for (i, at) in positions.into_iter().enumerate() {
        let mut before = [0; 512];
        View::new(out.as_file(), at, 512, cancel)?.read_at(0, &mut before)?;
        if before != p.original[i] {
            return Err(io::Error::other("NTFS boot records changed during copy"));
        }
        out.seek(SeekFrom::Start(at))?;
        out.write_all(&p.replacement[i])?;
    }
    out.as_file().sync_all()?;
    let staged = View::new(out.as_file(), base, length, cancel)?;
    for (i, at) in positions.into_iter().enumerate() {
        let mut after = [0; 512];
        staged.read_at(at - base, &mut after)?;
        if after != p.replacement[i] {
            return Err(io::Error::other("NTFS boot sector read-back failed"));
        }
    }
    let (g, _, _) = mft::geometry(&staged, base)?;
    if out.as_file().metadata()?.len() != snapshot.size
        || g != p.layout
        || verify(&staged, g, u64::from(sector))? != p.report.index_size
    {
        return Err(io::Error::other("rebuilt NTFS metadata failed validation"));
    }
    filesystem::publish(out, destination, snapshot, cancel)?;
    Ok(p.report)
}
