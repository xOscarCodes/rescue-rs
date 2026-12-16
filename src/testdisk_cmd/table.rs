//! The destructive commands in tdiskop.c and tpartwr.c produce fresh raw
//! copies only. Never select a subset of the results of a scripted search.
use super::{Geometry, headers};
use crate::{
    Cancel, View, boot,
    disk::{self, Architecture, Layout, MbrChange, Partition, Table},
    ext, invalid,
    source::Snapshot,
};
use serde::Serialize;
use std::{io, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TableChange {
    Delete,
    MbrCode,
    Write,
}

#[derive(Debug, Serialize)]
pub struct TableReport {
    pub change: TableChange,
    pub scheme: &'static str,
    /// Logical size of the new raw disk image.
    pub bytes: u64,
    /// Number of data partitions linked from the output table.
    pub partitions: usize,
    pub detail: String,
}

impl TableChange {
    pub(super) fn check(self, scheme: Option<&str>, geometry: Geometry) -> io::Result<()> {
        match (self, scheme) {
            (Self::Write, Some("mbr"))
                if geometry.heads.unwrap_or(255) != 255 || geometry.sectors.unwrap_or(63) != 63 =>
            {
                Err(invalid(
                    "MBR reconstruction uses 255 heads and 63 sectors per track",
                ))
            }
            (_, Some("mbr")) | (Self::Write, Some("gpt")) => Ok(()),
            (Self::Write, _) => Err(invalid("write requires partition_i386 or partition_gpt")),
            _ => Err(invalid("delete and mbr_code require partition_i386")),
        }
    }

    pub(super) fn apply(
        self,
        source: &Snapshot,
        destination: &Path,
        architecture: Architecture,
        layout: &Layout,
        cancel: &Cancel,
    ) -> io::Result<TableReport> {
        let (table, scheme) = match architecture {
            Architecture::Mbr => (Table::Mbr, "MBR"),
            Architecture::Gpt if self == Self::Write => (Table::Gpt, "GPT"),
            _ => return Err(invalid("unsupported table change")),
        };
        let sector = layout.sector_size;
        let mut partitions = layout.partitions.len();
        let detail = match self {
            Self::Delete | Self::MbrCode => {
                let action = if self == Self::Delete {
                    partitions = 0;
                    MbrChange::Clear
                } else {
                    MbrChange::Bootstrap
                };
                disk::change_mbr_in(source, destination, sector, cancel, action)?
            }
            Self::Write => {
                disk::check_repair_table(layout)?;
                if partitions == 0 {
                    return Err(invalid("no partitions found for recovery"));
                }
                let ss = u64::from(sector);
                let view = View::new(&source.file, 0, source.size, cancel)?;
                if !source.size.is_multiple_of(ss) {
                    return Err(invalid("expected a sector-aligned whole disk image"));
                }
                if table == Table::Gpt && layout.scheme == "GPT" {
                    // A verified copy is stronger evidence than inferred starts.
                    // Preserve its slots, identifiers, labels and padding.
                    check_gpt_donor(&view, layout, ss)?;
                    disk::repair_gpt_in(source, destination, sector, cancel)?;
                    format!(
                        "Restored the missing GPT copy from its validated counterpart ({partitions} partitions)"
                    )
                } else {
                    if layout.scheme != "unknown" {
                        return Err(invalid(
                            "a partition table survives, review it before rebuilding",
                        ));
                    }
                    check_space(&view, table, ss)?;
                    let limit = if table == Table::Mbr { 4 } else { 128 };
                    if partitions > limit {
                        return Err(invalid("too many partitions for a scripted table write"));
                    }
                    for p in &layout.partitions {
                        check_primary(source, p, sector, cancel)?;
                    }
                    disk::rebuild_from_scan_in(source, destination, table, layout, cancel)?;
                    format!(
                        "Rebuilt {scheme} from {partitions} measured volumes. Verify the inferred boundaries before use."
                    )
                }
            }
        };
        Ok(TableReport {
            change: self,
            scheme,
            bytes: source.size,
            partitions,
            detail,
        })
    }
}

// A deep search must never drop an extra volume or silently replace a hybrid
// table. The GPT repair engine checks both headers, arrays and their CRCs.
fn check_gpt_donor(view: &View<'_>, layout: &Layout, ss: u64) -> io::Result<()> {
    if layout.warnings.len() != 1 || layout.partitions.iter().any(|p| p.order.is_none()) {
        return Err(invalid(
            "expected one surviving GPT copy and no additional candidates",
        ));
    }
    disk::reject_other_formats(view, ss, true)?;
    check_protective_mbr(view, ss)
}

pub(super) fn check_protective_mbr(view: &View<'_>, ss: u64) -> io::Result<()> {
    let mut mbr = [0; 512];
    view.read_at(0, &mut mbr)?;
    let span = (view.len() / ss - 1).min(u64::from(u32::MAX)) as u32;
    if mbr[510..] != [0x55, 0xaa]
        || mbr[446] != 0
        || mbr[450] != 0xee
        || mbr[454..458] != 1u32.to_le_bytes()
        || mbr[458..462] != span.to_le_bytes()
        || mbr[462..510] != [0; 48]
    {
        return Err(invalid(
            "expected a single protective MBR covering the GPT disk",
        ));
    }
    Ok(())
}

fn check_space(view: &View<'_>, table: Table, ss: u64) -> io::Result<()> {
    let mut mbr = [0; 512];
    view.read_at(0, &mut mbr)?;
    disk::reject_other_formats(view, ss, false)?;
    if mbr[446..510] != [0; 64] || !matches!(mbr[510..], [0, 0] | [0x55, 0xaa]) {
        return Err(invalid(
            "partition slots or signature contain conflicting data",
        ));
    }
    if table == Table::Gpt {
        // Reserve one header and the entire 128-entry array at each end.
        let bytes = ss + 16384;
        if view.len() <= ss + 2 * bytes {
            return Err(invalid("image too small for a GPT"));
        }
        let mut buf = vec![0; bytes as usize];
        for at in [ss, view.len() - bytes] {
            view.read_at(at, &mut buf)?;
            if buf.iter().any(|&b| b != 0) {
                return Err(invalid("new GPT metadata would replace nonempty sectors"));
            }
        }
    }
    Ok(())
}

fn check_primary(source: &Snapshot, p: &Partition, sector: u32, cancel: &Cancel) -> io::Result<()> {
    let ss = u64::from(sector);
    if p.order.is_some()
        || p.kind != "candidate"
        || p.source != "volume scan"
        || p.offset == 0
        || !p.offset.is_multiple_of(ss)
        || !p.size.is_multiple_of(ss)
        || p.offset
            .checked_add(p.size)
            .is_none_or(|end| end > source.size)
    {
        return Err(invalid(
            "write requires complete, aligned primary volume candidates",
        ));
    }
    let v = View::new(&source.file, p.offset, p.size, cancel)?;
    // An ext superblock at the same start can describe a larger volume.
    // Check its geometry against the available disk, even when the scanner
    // found a shorter FAT or NTFS candidate first.
    let remaining = source.size - p.offset;
    let sb = if remaining >= 2048 {
        let tail = View::new(&source.file, p.offset, remaining, cancel)?;
        ext::superblock_at(&tail, p.offset, 1024)?
    } else {
        None
    };
    let fs = p.filesystem.as_deref().unwrap_or("");
    match fs {
        "ext2" | "ext3" | "ext4"
            if sb.as_ref().is_some_and(|s| {
                s.filesystem == fs && s.volume_size == p.size && s.block_size >= ss
            }) =>
        {
            Ok(())
        }
        "FAT12" | "FAT16" | "FAT32" | "NTFS" | "exFAT" if sb.is_none() => {
            let status = boot::inspect(source, p.offset, p.size, sector, cancel)?;
            let report = headers::boot(&v, p.offset, sector, status, false, |_| Ok(()))?;
            if report.filesystem != fs
                || !report.primary.valid
                || report.backup.is_some_and(|b| !b.valid)
                || report.identical == Some(false)
            {
                return Err(invalid("candidate boot records are missing or disagree"));
            }
            if matches!(fs, "FAT12" | "FAT16" | "FAT32") {
                boot::check_fat_in(source, p.offset, p.size, sector, cancel)?;
            }
            Ok(())
        }
        _ => Err(invalid(
            "unsupported or ambiguous volume candidate, review the deep scan",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn the_checked_input_remains_open_until_publication() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("disk");
        let old = dir.path().join("original");
        let dst = dir.path().join("clear");
        let mut bytes = vec![0; 32 * 512];
        bytes[450] = 0x83;
        bytes[454] = 1;
        bytes[458] = 31;
        bytes[510..512].copy_from_slice(&[0x55, 0xaa]);
        fs::write(&path, &bytes)?;
        let source = Snapshot::open(&path)?;
        let cancel = Cancel::default();
        let layout = disk::advanced_layout_in(&source, 512, Architecture::Mbr, &cancel)?;
        fs::rename(&path, &old)?;
        fs::write(&path, b"replacement")?;
        let clear = |target| {
            TableChange::Delete.apply(&source, target, Architecture::Mbr, &layout, &cancel)
        };
        clear(&dst)?;
        bytes[446..510].fill(0);
        assert!(fs::read(&dst)? == bytes);
        assert_eq!(fs::read(&path)?, b"replacement");
        fs::OpenOptions::new()
            .write(true)
            .open(old)?
            .set_len(33 * 512)?;
        let changed = dir.path().join("changed");
        assert!(clear(&changed).is_err());
        assert!(!changed.exists());
        Ok(())
    }
}
