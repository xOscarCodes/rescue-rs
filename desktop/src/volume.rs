//! Advanced checks and copy repairs. The WebView can narrow a native selection
//! in exact bytes, but cannot supply a source or destination path.
use super::{Reply, Workspace};
use rescue::{Cancel, boot, disk, ext, hfs, ntfs};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Tool {
    Mft,
    Fat,
    Ntfs,
    Ext,
    Boot,
    FatBoot,
    Hfs,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    partition: Option<usize>,
    tool: Tool,
    save: bool,
    offset: String,
    length: String,
    sector: u32,
}

struct Selection {
    image: PathBuf,
    offset: u64,
    length: u64,
    sector: u32,
    disk_size: u64,
    filesystem: Option<String>,
}

#[derive(Serialize)]
pub(super) struct Bounds {
    offset: String,
    length: String,
    sector: u32,
    disk_size: String,
    filesystem: Option<String>,
}

impl Selection {
    fn bounds(self) -> Bounds {
        Bounds {
            offset: self.offset.to_string(),
            length: self.length.to_string(),
            sector: self.sector,
            disk_size: self.disk_size.to_string(),
            filesystem: self.filesystem,
        }
    }

    fn narrow(&self, req: &Request) -> Reply<(u64, u64)> {
        self.validate(&req.offset, &req.length, req.sector, req.tool)
    }

    fn validate(&self, offset: &str, length: &str, sector: u32, tool: Tool) -> Reply<(u64, u64)> {
        fn bytes(value: &str) -> Reply<u64> {
            if value.len() <= 20
                && value.bytes().all(|b| b.is_ascii_digit())
                && let Ok(n) = value.parse()
            {
                return Ok(n);
            }
            Err("Enter byte values as whole decimal numbers.".into())
        }
        let start = bytes(offset)?;
        let len = bytes(length)?;
        let outside = "The volume must fit inside the selected range.";
        let delta = start.checked_sub(self.offset).ok_or(outside)?;
        if len == 0 || delta > self.length || len > self.length - delta {
            return Err(outside.into());
        }
        if !matches!(sector, 512 | 1024 | 2048 | 4096) {
            return Err("Unsupported sector size.".into());
        }
        let alignment = match tool {
            Tool::Ext | Tool::Mft => 1, // geometry comes from the selected volume
            Tool::Hfs => 512,
            _ => u64::from(sector),
        };
        if !start.is_multiple_of(alignment) || !len.is_multiple_of(alignment) {
            return Err(format!(
                "Offset and length must be multiples of {alignment} bytes."
            ));
        }
        Ok((start, len))
    }
}

#[derive(Serialize, Default)]
pub(super) struct Findings {
    summary: String,
    can_save: bool,
    destination: Option<PathBuf>,
    // Group, volume-relative block, absolute byte offset. Dense filesystems
    // may have many copies, so keep common geometry out of individual rows.
    superblocks: Vec<(String, String, String)>,
}

impl Findings {
    fn mft(r: ntfs::MftReport) -> Self {
        use ntfs::MftStatus::*;
        let (status, can_save) = match r.status {
            Matching => ("Both prefixes match and passed validation.", false),
            RepairPrimary => ("The mirror can restore the primary prefix.", true),
            RepairMirror => ("The primary prefix can restore the mirror.", true),
            BothInvalid => ("Neither prefix passed validation.", false),
            Ambiguous => ("The evidence conflicts. Neither copy was chosen.", false),
        };
        let mut summary = format!(
            "{status}\nPrimary at byte {} · Mirror at byte {}\n{} bytes compared · {} bytes per record",
            r.primary_offset, r.mirror_offset, r.mirrored_bytes, r.record_size
        );
        if !r.differing_records.is_empty() {
            summary.push_str(&format!("\nDiffering records {:?}", r.differing_records));
        }
        for (name, error) in [("Primary", r.primary_error), ("Mirror", r.mirror_error)] {
            if let Some(error) = error {
                summary.push_str(&format!("\n{name} · {error}"));
            }
        }
        Self {
            summary,
            can_save,
            ..Self::default()
        }
    }

    fn ntfs(r: ntfs::BootReport) -> Self {
        let serial = if r.serial_preserved {
            "Serial number preserved"
        } else {
            "Lost serial number set to zero"
        };
        Self {
            summary: format!(
                "Primary at byte {} · Backup at byte {}\nMFT at byte {} · Mirror at byte {}\nCluster {} B · FILE record {} B · Index {} B\n{serial}",
                r.primary_offset,
                r.backup_offset,
                r.mft_offset,
                r.mirror_offset,
                r.cluster_size,
                r.record_size,
                r.index_size
            ),
            can_save: true,
            ..Self::default()
        }
    }

    fn ext(copies: Vec<ext::Superblock>) -> Self {
        let Some(first) = copies.first() else {
            return Self {
                summary: "No matching ext superblocks in this range.".into(),
                ..Self::default()
            };
        };
        let checksum = if first.checksum_verified {
            "Checksums verified"
        } else {
            "No checksum stored"
        };
        let mut summary = format!(
            "{} · {} bytes · {} B blocks · {checksum}\nUUID {}",
            first.filesystem, first.volume_size, first.block_size, first.uuid
        );
        if !first.label.is_empty() {
            summary.push_str(" · Label ");
            summary.push_str(&first.label);
        }
        let superblocks = copies
            .into_iter()
            .map(|s| {
                (
                    s.group.to_string(),
                    s.block.to_string(),
                    s.offset.to_string(),
                )
            })
            .collect();
        Self {
            summary,
            superblocks,
            ..Self::default()
        }
    }
}

impl Request {
    fn check(&self, image: &Path, base: u64, len: u64, cancel: &Cancel) -> io::Result<Findings> {
        match self.tool {
            Tool::Mft => ntfs::check_mft_in(image, base, len, cancel).map(Findings::mft),
            Tool::Ntfs => ntfs::inspect_boot_rebuild(image, base, len, self.sector, cancel)
                .map(Findings::ntfs),
            Tool::Ext => ext::superblocks(image, base, Some(len), cancel).map(Findings::ext),
            Tool::Fat => {
                let (summary, can_save) =
                    boot::compare_fat_report(image, base, len, self.sector, cancel)?;
                Ok(Findings {
                    summary,
                    can_save,
                    ..Findings::default()
                })
            }
            _ => Err(io::Error::other(
                "This operation requires a new image copy.",
            )),
        }
    }

    fn copy(
        &self,
        image: &Path,
        dest: &Path,
        base: u64,
        len: u64,
        cancel: &Cancel,
    ) -> io::Result<String> {
        match self.tool {
            Tool::Mft => {
                let report = ntfs::repair_mft_in(image, dest, base, len, cancel)?;
                let side = if report.status == ntfs::MftStatus::RepairPrimary {
                    "primary"
                } else {
                    "mirror"
                };
                Ok(format!(
                    "Restored and verified the {side} MFT prefix ({} bytes).",
                    report.mirrored_bytes
                ))
            }
            Tool::Ntfs => ntfs::rebuild_boot(image, dest, base, len, self.sector, cancel)
                .map(|r| Findings::ntfs(r).summary),
            Tool::Fat => boot::repair_fat(image, dest, base, len, self.sector, cancel),
            Tool::Boot => boot::repair(image, dest, base, len, self.sector, cancel),
            Tool::FatBoot => boot::rebuild_fat(image, dest, base, len, self.sector, cancel),
            Tool::Hfs => hfs::repair_header(image, dest, base, len, cancel).map(|digest| {
                format!("Restored the damaged volume header.\nRaw copy SHA-256 · {digest}")
            }),
            Tool::Ext => Err(io::Error::other("Superblock discovery is read-only.")),
        }
    }
}

const CANCELLED: &str = "Operation cancelled.";

impl Workspace {
    fn selection(&self, partition: Option<usize>, cancel: &Cancel) -> Reply<Selection> {
        if cancel.cancelled() {
            return Err(CANCELLED.into());
        }
        let s = self.lock();
        let image = s.image.clone().ok_or("Choose an image first.")?;
        let (offset, length) = s.range(partition)?;
        let (disk_size, sector, filesystem) = if let Some(layout) = &s.layout {
            let fs = partition.and_then(|i| layout.partitions[i].filesystem.clone());
            (layout.size, layout.sector_size, fs)
        } else {
            drop(s);
            // Uninspected whole image. Use the logical media size even for EWF.
            let disk = disk::inspect(&image, 512, false, cancel).map_err(|e| e.to_string())?;
            (disk.size, disk.sector_size, None)
        };
        let length = length.unwrap_or(disk_size);
        if offset > disk_size || length > disk_size - offset {
            return Err("The partition extends beyond the image.".into());
        }
        Ok(Selection {
            image,
            offset,
            length,
            disk_size,
            sector,
            filesystem,
        })
    }

    pub(super) fn backup_bounds(
        &self,
        partition: Option<usize>,
        offset: &str,
        length: &str,
        sector: u32,
        cancel: &Cancel,
    ) -> Reply<(u64, u64)> {
        self.selection(partition, cancel)?
            .validate(offset, length, sector, Tool::Boot)
    }

    fn run_volume(
        &self,
        req: Request,
        pick: impl FnOnce() -> Reply<Option<PathBuf>>,
        cancel: Cancel,
    ) -> Reply<Option<Findings>> {
        let selected = self.selection(req.partition, &cancel)?;
        let (base, len) = selected.narrow(&req)?;
        let failure = |e: io::Error| match e.kind() {
            _ if cancel.cancelled() => CANCELLED.into(),
            ErrorKind::AlreadyExists => {
                "Choose a new filename. Existing files cannot be replaced.".into()
            }
            ErrorKind::StorageFull => {
                "Choose a drive with space for the entire raw disk image.".into()
            }
            _ => e.to_string(),
        };
        if !req.save {
            return req
                .check(&selected.image, base, len, &cancel)
                .map(Some)
                .map_err(failure);
        }
        if matches!(req.tool, Tool::Ext) {
            return Err("Superblock discovery is read-only.".into());
        }
        let Some(destination) = pick()? else {
            return Ok(None);
        };
        if destination.to_str().is_none() {
            return Err("Select a path with a valid Unicode name.".into());
        }
        if cancel.cancelled() {
            return Err(CANCELLED.into());
        }
        let summary = req
            .copy(&selected.image, &destination, base, len, &cancel)
            .map_err(failure)?;
        Ok(Some(Findings {
            summary,
            destination: Some(destination),
            ..Findings::default()
        }))
    }
}

#[tauri::command]
pub(super) async fn volume_bounds(
    state: State<'_, Workspace>,
    partition: Option<usize>,
) -> Reply<Bounds> {
    state
        .worker(move |ws, cancel| ws.selection(partition, &cancel).map(Selection::bounds))
        .await
}

#[tauri::command]
pub(super) async fn volume_tool(
    app: AppHandle,
    state: State<'_, Workspace>,
    request: Request,
) -> Reply<Option<Findings>> {
    state
        .worker(move |ws, cancel| {
            ws.run_volume(
                request,
                || {
                    app.dialog()
                        .file()
                        .set_title("Save a repaired copy of the entire disk under a new name")
                        .set_file_name("Rescue-repaired.img")
                        .blocking_save_file()
                        .map(|p| p.into_path().map_err(|e| e.to_string()))
                        .transpose()
                },
                cancel,
            )
        })
        .await
}

#[cfg(test)]
mod tests;
