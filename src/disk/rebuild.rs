//! Rebuild tables only from explicit, non-overlapping volume selections.
//! A rebuilt table is a hypothesis. It does not restore bootloader code.
use super::*;
use sha2::{Digest, Sha256};

/// Partition table to create on the new image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Table {
    Mbr,
    Gpt,
}

struct Volume {
    start: u64,
    count: u64,
    kind: u8,
    label: &'static str,
}
fn volumes(view: &View<'_>, offsets: &[u64], ss: u64, table: Table) -> io::Result<Vec<Volume>> {
    let count = view.len() / ss;
    let span = 16384 / ss;
    let (first, end, limit) = match table {
        Table::Mbr => (1, count, 4),
        Table::Gpt => (2 + span, count.saturating_sub(span + 1), 128),
    };
    if !view.len().is_multiple_of(ss) || offsets.is_empty() || offsets.len() > limit {
        return Err(invalid(format!(
            "select 1..={limit} volumes in a sector-aligned image"
        )));
    }
    // A previously valid GPT takes precedence over all MBR entries. Do not
    // write a new MBR that readers will silently ignore.
    if table == Table::Mbr && (gpt(view, ss, true)?.is_some() || gpt(view, ss, false)?.is_some()) {
        return Err(invalid("a GPT is still present, cannot rebuild as MBR"));
    }
    let mut starts = offsets.to_vec();
    starts.sort_unstable();
    let mut next = first;
    let mut list = Vec::new();
    for start in starts {
        if !start.is_multiple_of(ss) || start / ss < next || start / ss >= end {
            return Err(invalid("unaligned, overlapping or reserved volume start"));
        }
        let mut b = [0; 2048];
        let n = (view.len() - start).min(b.len() as u64) as usize;
        view.read_at(start, &mut b[..n])?;
        let (label, bytes) = filesystem(&b[..n])
            .ok_or_else(|| invalid(format!("unrecognised volume at byte {start}")))?;
        let start = start / ss;
        let length = bytes / ss;
        if !bytes.is_multiple_of(ss)
            || length == 0
            || length > end - start
            || (table == Table::Mbr && start + length - 1 > u32::MAX as u64)
        {
            return Err(invalid("volume does not fit the partition table or image"));
        }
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
            count: length,
            kind,
            label,
        });
        next = start + length;
    }
    Ok(list)
}

fn legacy_entry(e: &mut [u8], kind: u8, start: u64, count: u64) {
    e[1..4].copy_from_slice(if kind == 0xee {
        &[0, 2, 0]
    } else {
        &[0xfe, 0xff, 0xff]
    });
    e[4] = kind;
    e[5..8].fill(0xff);
    e[8..12].copy_from_slice(&(start as u32).to_le_bytes());
    e[12..16].copy_from_slice(&(count as u32).to_le_bytes());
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
        let kind = if v.kind == 0x83 {
            [
                0xaf, 0x3d, 0xc6, 0x0f, 0x83, 0x84, 0x72, 0x47, 0x8e, 0x79, 0x3d, 0x69, 0xd8, 0x47,
                0x7d, 0xe4,
            ]
        } else {
            [
                0xa2, 0xa0, 0xd0, 0xeb, 0xe5, 0xb9, 0x33, 0x44, 0x87, 0xc0, 0x68, 0xb6, 0xb7, 0x26,
                0x99, 0xc7,
            ]
        };
        e[..16].copy_from_slice(&kind);
        e[16..32].copy_from_slice(&identifier(seed, 1 + i as u32));
        e[32..40].copy_from_slice(&v.start.to_le_bytes());
        e[40..48].copy_from_slice(&(v.start + v.count - 1).to_le_bytes());
        for (slot, c) in e[56..]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(v.label.encode_utf16())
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

/// Create a new disk image with a replacement partition table. Select absolute
/// byte offsets after reviewing a deep scan. This replaces all partition records
/// in the copy, including unselected entries. MBR supports four primaries.
/// The source file and existing destinations are never modified.
pub fn rebuild(
    image: &Path,
    destination: &Path,
    sector: u32,
    table: Table,
    offsets: &[u64],
    cancel: &Cancel,
) -> io::Result<()> {
    let ss = sector_size(sector)?;
    let snapshot = crate::source::Snapshot::open(image)?;
    let view = View::new(&snapshot.file, 0, snapshot.size, cancel)?;
    let list = volumes(&view, offsets, ss, table)?;
    let mut out = stage(destination)?;
    let blocks = snapshot.size / ss;
    let (digest, copied) = crate::output::copy_hash(view, &mut out)?;
    if copied != snapshot.size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let mut mbr = [0; 66];
    mbr[64..].copy_from_slice(&[0x55, 0xaa]);
    if table == Table::Gpt {
        legacy_entry(&mut mbr, 0xee, 1, (blocks - 1).min(u32::MAX as u64));
        write_gpt(&mut out, &list, ss, blocks, digest.as_bytes())?;
    } else {
        for (slot, v) in mbr.as_chunks_mut::<16>().0.iter_mut().zip(&list) {
            legacy_entry(slot, v.kind, v.start, v.count);
        }
    }
    out.seek(SeekFrom::Start(446))?;
    out.write_all(&mbr)?;
    out.flush()?;
    let check = inspect(out.path(), sector, false, cancel)?;
    let expected = if table == Table::Gpt { "GPT" } else { "MBR" };
    if check.scheme != expected
        || !check.warnings.is_empty()
        || check.partitions.len() != list.len()
        || check.partitions.iter().zip(list).any(|(p, v)| {
            p.offset != v.start * ss
                || p.size != v.count * ss
                || p.filesystem.as_deref() != Some(v.label)
        })
    {
        return Err(invalid("rebuilt table failed read-back validation"));
    }
    snapshot.check()?;
    commit(out, destination, cancel)
}
