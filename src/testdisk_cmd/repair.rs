//! TestDisk fat1x.c, fat32.c, texfat.c, tntfs.c and thfs.c.
//! The script identifies the requested action, never the authority to write.
//! Validation and publication use the same pinned image as table selection.
use crate::{
    Cancel, View,
    boot::{self, Donor, Kind},
    hfs, invalid, ntfs,
    source::Snapshot,
};
use serde::Serialize;
use std::{io, ops::Range, path::Path};

/// One copy-only repair. "Original" and "backup" identify the donor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Repair {
    OriginalFat,
    BackupFat,
    #[serde(rename = "originalexFAT")]
    OriginalExfat,
    #[serde(rename = "backupexFAT")]
    BackupExfat,
    OriginalNtfs,
    BackupNtfs,
    OriginalHfsp,
    BackupHfsp,
    RepairMft,
    RepairFat,
    InitRoot,
    RebuildBs,
}

#[derive(Debug, Serialize)]
pub struct RepairReport {
    pub repair: Repair,
    /// Size of the whole raw image, including other partitions.
    pub bytes: u64,
    /// Absolute start and byte length of the selected volume.
    pub offset: u64,
    pub length: u64,
    pub detail: String,
    /// HFS header restoration hashes the entire copy while writing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// Source evidence for a successful MFT repair.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mft: Option<ntfs::MftReport>,
}

impl Repair {
    pub(super) fn parse(words: &[&str]) -> io::Result<Self> {
        // tntfs.c consumes noconfirm *before* the boot-sector command.
        // Accept it only where it has meaning. All checks still apply.
        match words {
            ["boot", "originalfat"] => Ok(Self::OriginalFat),
            ["boot", "backupfat"] => Ok(Self::BackupFat),
            ["boot", "originalexFAT"] => Ok(Self::OriginalExfat),
            ["boot", "backupexFAT"] => Ok(Self::BackupExfat),
            ["boot", "originalntfs"] | ["boot", "noconfirm", "originalntfs"] => {
                Ok(Self::OriginalNtfs)
            }
            ["boot", "backupntfs"] | ["boot", "noconfirm", "backupntfs"] => Ok(Self::BackupNtfs),
            ["superblock", "originalhfsp"] => Ok(Self::OriginalHfsp),
            ["superblock", "backuphfsp"] => Ok(Self::BackupHfsp),
            ["boot", "repairmft"] => Ok(Self::RepairMft),
            ["boot", "repairfat"] => Ok(Self::RepairFat),
            ["boot", "initroot"] => Ok(Self::InitRoot),
            ["boot", "rebuildbs", "write"] | ["boot", "rebuildbs", "noconfirm", "write"] => {
                Ok(Self::RebuildBs)
            }
            _ => Err(invalid("unsupported TestDisk boot or superblock command")),
        }
    }

    pub(super) fn apply(
        self,
        source: &Snapshot,
        destination: &Path,
        volume: Range<u64>,
        sector: u32,
        mbr_type: Option<&str>,
        cancel: &Cancel,
    ) -> io::Result<RepairReport> {
        let base = volume.start;
        let length = volume.end - base;
        let restore = |kind, donor| {
            boot::repair_in(
                source,
                destination,
                base,
                length,
                sector,
                cancel,
                Some((kind, donor)),
            )
        };
        let mut sha256 = None;
        let mut mft = None;
        let detail = match self {
            Self::OriginalFat => restore(Kind::Fat32, Donor::Original)?,
            Self::BackupFat => restore(Kind::Fat32, Donor::Backup)?,
            Self::OriginalExfat => restore(Kind::Exfat, Donor::Original)?,
            Self::BackupExfat => restore(Kind::Exfat, Donor::Backup)?,
            Self::OriginalNtfs => restore(Kind::Ntfs, Donor::Original)?,
            Self::BackupNtfs => restore(Kind::Ntfs, Donor::Backup)?,
            Self::OriginalHfsp | Self::BackupHfsp => {
                let donor = if self == Self::OriginalHfsp {
                    Donor::Original
                } else {
                    Donor::Backup
                };
                sha256 = Some(hfs::repair_header_in(
                    source,
                    destination,
                    base,
                    length,
                    cancel,
                    Some(donor),
                )?);
                let primary = base + 1024;
                let alternate = base + length - 1024;
                let (from, to) = if donor == Donor::Original {
                    (primary, alternate)
                } else {
                    (alternate, primary)
                };
                format!("Restored HFS volume header at byte {to} from byte {from} (512 bytes)")
            }
            Self::RepairFat => {
                boot::repair_fat_in(source, destination, base, length, sector, cancel)?
            }
            Self::InitRoot => {
                boot::init_fat_root_in(source, destination, base, length, sector, cancel)?
            }
            Self::RebuildBs => {
                rebuild(source, destination, base, length, sector, mbr_type, cancel)?
            }
            Self::RepairMft => {
                // The MFT reader can handle padding and infer a sector size.
                // Here both must agree with the selected script geometry.
                let mut header = [0; 512];
                let disk = View::new(&source.file, base, length, cancel)?;
                disk.read_at(0, &mut header)?;
                let ss = u64::from(sector);
                let sectors = u64::from_le_bytes(header[40..48].try_into().unwrap());
                if !length.is_multiple_of(ss)
                    || u64::from(u16::from_le_bytes([header[11], header[12]])) != ss
                    || sectors.checked_add(1) != Some(length / ss)
                {
                    return Err(invalid("selected geometry does not match the NTFS volume"));
                }
                let mut backup = [0; 512];
                disk.read_at(length - ss, &mut backup)?;
                if header != backup {
                    return Err(invalid(
                        "NTFS boot sectors differ, check boot records first",
                    ));
                }
                let report =
                    ntfs::repair_mft_from(source, destination, base, Some(length), cancel)?;
                let (from, to) = if report.status == ntfs::MftStatus::RepairPrimary {
                    (report.mirror_offset, report.primary_offset)
                } else {
                    (report.primary_offset, report.mirror_offset)
                };
                let detail = format!(
                    "Restored NTFS MFT prefix at byte {to} from byte {from} ({} bytes)",
                    report.mirrored_bytes
                );
                mft = Some(report);
                detail
            }
        };
        Ok(RepairReport {
            repair: self,
            bytes: source.size,
            offset: base,
            length,
            detail,
            sha256,
            mft,
        })
    }
}

// adv.c selects a single reconstruction from the partition type. The MBR
// narrows the search but cannot prove a filesystem or its geometry. Never
// try another reader when validation fails.
fn rebuild(
    source: &Snapshot,
    destination: &Path,
    base: u64,
    length: u64,
    sector: u32,
    mbr_type: Option<&str>,
    cancel: &Cancel,
) -> io::Result<String> {
    let bits = match mbr_type {
        Some("0x01" | "0x11") => 12,
        Some("0x04" | "0x06" | "0x0e" | "0x14" | "0x16" | "0x1e") => 16,
        Some("0x0b" | "0x0c" | "0x1b" | "0x1c") => 32,
        Some("0x07" | "0x17") => {
            boot::check_missing_boot(source, base, length, sector, cancel)?;
            let r = ntfs::rebuild_boot_in(source, destination, base, length, sector, cancel)?;
            return Ok(format!(
                "Rebuilt NTFS headers at bytes {} and {} from MFT at byte {} ({} bytes/cluster). For data recovery only. Do not boot the image.",
                r.primary_offset, r.backup_offset, r.mft_offset, r.cluster_size
            ));
        }
        _ => {
            return Err(invalid(
                "rebuildbs needs an unambiguous FAT or NTFS MBR slot",
            ));
        }
    };
    boot::rebuild_fat_in(
        source,
        destination,
        base,
        length,
        sector,
        cancel,
        Some(bits),
    )
}
