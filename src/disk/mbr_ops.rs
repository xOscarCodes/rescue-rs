//! Legacy i386 actions adapted from TestDisk's src/parti386.c. Both are
//! copy-only, require an existing DOS table and leave the disk ID intact.
use super::{
    Partition, extended, legacy, mbr_entry, sector_size, tables, testdisk_boot::BOOTSTRAP,
};
use crate::{Cancel, View, filesystem, invalid, source::Snapshot};
use std::{
    io::{self, Seek, SeekFrom, Write},
    path::Path,
};

pub(crate) enum Change {
    Clear,
    Bootstrap,
}

// A protective record or even a damaged GPT header is evidence against
// editing sector zero. Also check other common sector sizes, in case the
// caller chose a different logical block size from the original disk.
pub(super) fn reject_gpt(view: &View<'_>) -> io::Result<()> {
    reject_other_gpt(view, None)
}

fn reject_other_gpt(view: &View<'_>, allowed: Option<u64>) -> io::Result<()> {
    for unit in [512, 1024, 2048, 4096] {
        if Some(unit) != allowed && view.len() >= 2 * unit && view.len().is_multiple_of(unit) {
            for at in [unit, view.len() - unit] {
                let mut magic = [0; 8];
                view.read_at(at, &mut magic)?;
                if &magic == b"EFI PART" {
                    return Err(invalid("conflicting GPT header present"));
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn reject_other_formats(view: &View<'_>, ss: u64, has_gpt: bool) -> io::Result<()> {
    reject_other_gpt(view, has_gpt.then_some(ss))?;
    let mut head = vec![0; view.len().min(legacy::LOOKAHEAD as u64) as usize];
    view.read_at(0, &mut head)?;
    if &head[..2] == b"ER"
        || &head[508..510] == b"\xda\xbe"
        || head.get(0x600..0x604) == Some(b"BRFR")
        || matches!(
            &head[3..11],
            b"NTFS    " | b"EXFAT   " | b"-FVE-FS-" | b"ReFS    "
        )
        || legacy::Probes::new(head.len(), ss).probe(&head)?.is_some()
    {
        return Err(invalid("sector zero has another filesystem or disk label"));
    }
    Ok(())
}

// The general inspector can skip incomplete entries for recovery. A table
// edit requires an unambiguous chain, including inactive slots and links.
fn chain(view: &View<'_>, ss: u64, base: u64, len: u64) -> io::Result<()> {
    let mut relative = 0;
    for _ in 0..512 {
        let mut e = [0; 512];
        view.read_at((base + relative) * ss, &mut e)?;
        let (kind, start, count) = mbr_entry(&e[446..462]);
        if e[510..] != [0x55, 0xaa]
            || !matches!(e[446], 0 | 128)
            || matches!(kind, 0 | 0xee)
            || extended(kind)
            || start == 0
            || count == 0
            || relative + start + count > len
            || e[478..510] != [0; 32]
        {
            return Err(invalid("invalid or ambiguous logical partition"));
        }
        if e[462..478] == [0; 16] {
            return Ok(());
        }
        let (next_kind, next, span) = mbr_entry(&e[462..478]);
        if e[462] != 0
            || !extended(next_kind)
            || next < relative + start + count
            || span == 0
            || next + span > len
        {
            return Err(invalid("invalid or non-forward EBR link"));
        }
        relative = next;
    }
    Err(invalid("excessively long EBR chain"))
}

fn checked_table(
    view: &View<'_>,
    sector: u32,
    ss: u64,
    first: &[u8],
) -> io::Result<Vec<Partition>> {
    if first[510..512] != [0x55, 0xaa] {
        return Err(invalid("legacy MBR signature missing"));
    }
    reject_other_formats(view, ss, false)?;
    let mut ranges = Vec::new();
    let mut active = false;
    let mut container = false;
    for entry in first[446..510].as_chunks::<16>().0 {
        if entry == &[0; 16] {
            continue;
        }
        let (kind, start, count) = mbr_entry(entry);
        if matches!(kind, 0 | 0xee)
            || start == 0
            || count == 0
            || start + count > view.len() / ss
            || start + count > u64::from(u32::MAX) + 1
            || !matches!(entry[0], 0 | 128)
            || (entry[0] == 128 && (active || extended(kind)))
            || (extended(kind) && container)
            || ranges.iter().any(|&(a, b)| start < b && a < start + count)
        {
            return Err(invalid(
                "invalid, protective or ambiguous MBR partition entries",
            ));
        }
        active |= entry[0] == 128;
        if extended(kind) {
            container = true;
            chain(view, ss, start, count)?;
        }
        ranges.push((start, start + count));
    }
    let mut layout = tables(view, sector, ss, None)?;
    if layout.scheme != "MBR" || layout.partitions.is_empty() || !layout.warnings.is_empty() {
        return Err(invalid("expected a consistent, nonempty legacy MBR"));
    }
    let expected = std::mem::take(&mut layout.partitions);
    legacy::tables(view, &mut layout, super::Architecture::Auto)?;
    if !layout.partitions.is_empty() {
        return Err(invalid("conflicting disk label alongside MBR"));
    }
    Ok(expected)
}

pub(crate) fn change_copy(
    source: &Snapshot,
    destination: &Path,
    sector: u32,
    cancel: &Cancel,
    action: Change,
) -> io::Result<String> {
    let ss = sector_size(sector)?;
    if source.size < 2 * ss || !source.size.is_multiple_of(ss) {
        return Err(invalid("expected a sector-aligned whole disk image"));
    }
    let view = View::new(&source.file, 0, source.size, cancel)?;
    let mut first = vec![0; ss as usize];
    view.read_at(0, &mut first)?;
    let expected = checked_table(&view, sector, ss, &first)?;
    let mut updated = first.clone();
    let (range, message) = match action {
        Change::Clear => {
            updated[446..510].fill(0);
            (
                446..510,
                "Cleared the four MBR partition slots on a new image copy",
            )
        }
        Change::Bootstrap => {
            updated[..BOOTSTRAP.len()].copy_from_slice(&BOOTSTRAP);
            (
                0..BOOTSTRAP.len(),
                "Restored the 440-byte TestDisk MBR bootstrap on a new image copy",
            )
        }
    };
    if updated == first {
        return Err(invalid("the requested MBR bytes are already present"));
    }
    source.check()?;
    let mut out = filesystem::stage(destination)?;
    let mut input = io::BufReader::with_capacity(256 * 1024, view);
    if io::copy(&mut input, &mut out)? != source.size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let mut readback = vec![0; ss as usize];
    View::new(out.as_file(), 0, ss, cancel)?.read_at(0, &mut readback)?;
    if readback != first {
        return Err(io::Error::other("MBR changed during image copy"));
    }
    out.seek(SeekFrom::Start(range.start as u64))?;
    out.write_all(&updated[range])?;
    out.as_file().sync_all()?;
    let staged = View::new(out.as_file(), 0, source.size, cancel)?;
    staged.read_at(0, &mut readback)?;
    if readback != updated || out.as_file().metadata()?.len() != source.size {
        return Err(io::Error::other(
            "staged MBR sector failed read-back verification",
        ));
    }
    let layout = tables(&staged, sector, ss, None)?;
    let verified = match action {
        Change::Clear => layout.scheme == "unknown" && layout.partitions.is_empty(),
        Change::Bootstrap => layout.scheme == "MBR" && layout.partitions == expected,
    };
    if !verified || !layout.warnings.is_empty() {
        return Err(io::Error::other(
            "staged MBR partition interpretation changed unexpectedly",
        ));
    }
    filesystem::publish(out, destination, source, cancel)?;
    Ok(message.into())
}

/// Clear exactly bytes 446 through 509 on a new raw copy of a legacy MBR
/// image. Volume data and any EBR sectors stay in place but lose their links.
pub fn clear_mbr(
    image: &Path,
    destination: &Path,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<String> {
    change_copy(
        &Snapshot::open(image)?,
        destination,
        sector,
        cancel,
        Change::Clear,
    )
}

/// Replace only bytes 0 through 439 with the pinned TestDisk BIOS bootstrap
/// on a new raw image. The program never executes the bootstrap.
pub fn restore_mbr_code(
    image: &Path,
    destination: &Path,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<String> {
    change_copy(
        &Snapshot::open(image)?,
        destination,
        sector,
        cancel,
        Change::Bootstrap,
    )
}
