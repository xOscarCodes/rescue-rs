//! Native-only paths and exact per-volume identifiers for metadata recovery.
use super::{Reply, Workspace};

pub(super) mod copy;
#[cfg(test)]
mod partial_tests;
use rescue::{
    Cancel,
    filesystem::{self, Entry, Filesystem},
};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

const PAGE: usize = 100;
const CACHE_BYTES: usize = 32 * 1024 * 1024;
const CHANGED: &str = "The image changed. Browse the volume again.";

#[derive(PartialEq)]
struct Stamp {
    len: u64,
    modified: SystemTime,
    #[cfg(unix)]
    identity: (u64, u64),
}

impl Stamp {
    fn read(image: &Path) -> Reply<Self> {
        let m = image.metadata().map_err(|e| e.to_string())?;
        Ok(Self {
            len: m.len(),
            modified: m.modified().map_err(|e| e.to_string())?,
            #[cfg(unix)]
            identity: {
                use std::os::unix::fs::MetadataExt;
                (m.dev(), m.ino())
            },
        })
    }
}

pub(super) struct Browser {
    stamp: Stamp,
    base: u64,
    backup: Option<Boot>,
    filesystem: Option<Filesystem>,
    cache: Option<Vec<Entry>>,
    // Only offer IDs from the last successful page of this volume.
    available: Vec<(String, SaveMode)>,
    directories: Vec<(usize, String, String)>,
}

#[derive(Clone, Copy, PartialEq)]
struct Boot {
    length: u64,
    sector: u32,
}

impl From<Boot> for filesystem::Backup {
    fn from(b: Boot) -> Self {
        Self {
            length: b.length,
            sector: b.sector,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BackupRequest {
    offset: String,
    length: String,
    sector: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Query {
    backup: Option<BackupRequest>,
    partition: Option<usize>,
    search: String,
    deleted: bool,
    recoverable: bool,
    page: u32,
}

#[derive(Serialize)]
pub(super) struct Page {
    filesystem: Option<Filesystem>,
    base: String,
    total: u64,
    rows: Vec<Row>,
    has_more: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum SaveMode {
    #[default]
    Strict,
    PartialNtfs,
}

#[derive(Serialize)]
struct Estimate {
    percent: u8,
    lost_bytes: String,
}

impl Estimate {
    fn from_entry(e: &Entry) -> Option<Self> {
        if e.filesystem != Filesystem::Ntfs || !e.deleted || e.directory {
            return None;
        }
        Some(Self {
            percent: e.recoverable_percent?,
            lost_bytes: e.lost_bytes?.to_string(),
        })
    }
}

#[derive(Serialize)]
struct Row {
    // JavaScript numbers cannot represent all filesystem record IDs.
    id: String,
    path: String,
    size: String,
    directory: bool,
    deleted: bool,
    mode: Option<SaveMode>,
    estimate: Option<Estimate>,
}

impl Page {
    fn add(&mut self, q: &Query, e: &Entry) {
        if (q.deleted && !e.deleted)
            || (q.recoverable && (!e.recoverable || e.directory))
            || (!q.search.is_empty() && !e.path.to_lowercase().contains(&q.search))
        {
            return;
        }
        self.total += 1;
        if self.total <= u64::from(q.page) * PAGE as u64 {
            return;
        }
        if self.rows.len() == PAGE {
            self.has_more = true;
            return;
        }
        let estimate = Estimate::from_entry(e);
        let mode = if e.recoverable && !e.directory {
            Some(SaveMode::Strict)
        } else if estimate
            .as_ref()
            .is_some_and(|p| (1..=99).contains(&p.percent))
        {
            Some(SaveMode::PartialNtfs)
        } else {
            None
        };
        self.rows.push(Row {
            id: e.id.to_string(),
            path: e.path.clone(),
            size: e.size.to_string(),
            directory: e.directory,
            deleted: e.deleted,
            mode,
            estimate,
        });
    }
}

impl Workspace {
    fn list_page(&self, mut q: Query, cancel: Cancel) -> Reply<Page> {
        let (image, mut base, last) = {
            let mut s = self.lock();
            let last = s.browser.take();
            let base = s.range(q.partition)?.0;
            (s.image.clone().ok_or("Choose an image first.")?, base, last)
        };
        let stamp = Stamp::read(&image)?;
        let backup = if let Some(req) = &q.backup {
            let (start, length) =
                self.backup_bounds(q.partition, &req.offset, &req.length, req.sector, &cancel)?;
            base = start;
            Some(Boot {
                length,
                sector: req.sector,
            })
        } else {
            None
        };
        let mut browser = match last {
            Some(b) if b.stamp == stamp && b.base == base && b.backup == backup => b,
            _ => Browser {
                stamp,
                base,
                backup,
                // A valid backup can be the only readable boot record. Its
                // filesystem type comes from the validated listing below.
                filesystem: if backup.is_some() {
                    None
                } else {
                    Some(filesystem::detect(&image, base, &cancel).map_err(|e| {
                        format!("{e}. Select a supported volume under Inspect partitions or try a boot backup.")
                    })?)
                },
                directories: vec![],
                cache: None,
                available: vec![],
            },
        };
        let mut page = Page {
            filesystem: browser.filesystem,
            base: base.to_string(),
            total: 0,
            rows: vec![],
            has_more: false,
        };
        q.search = q.search.to_lowercase();
        if let Some(entries) = &browser.cache {
            for entry in entries {
                if cancel.cancelled() {
                    return Err("Cancelled".into());
                }
                page.add(&q, entry);
            }
        } else {
            // Cache only complete, validated listings. On large volumes filter
            // while streaming again, so even the last entry stays searchable.
            let mut remaining = CACHE_BYTES;
            let mut entries = Some(Vec::new());
            let visit = |entry: Entry| {
                page.filesystem = Some(entry.filesystem);
                page.add(&q, &entry);
                if let Some(rows) = &mut entries {
                    let cost = std::mem::size_of::<Entry>() + entry.path.capacity();
                    if cost > remaining {
                        entries = None;
                    } else {
                        remaining -= cost;
                        rows.push(entry);
                    }
                }
            };
            match backup {
                Some(b) => filesystem::list_with_backup(&image, base, b.into(), &cancel, visit),
                None => filesystem::list(&image, base, &cancel, visit),
            }
            .map_err(|e| e.to_string())?;
            browser.filesystem = page.filesystem;
            browser.cache = entries;
        }
        if Stamp::read(&image)? != browser.stamp {
            return Err(CHANGED.into());
        }
        browser.available = page
            .rows
            .iter()
            .filter_map(|r| r.mode.map(|mode| (r.id.clone(), mode)))
            .collect();
        browser.directories = page
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.directory)
            .map(|(index, row)| (index, row.id.clone(), row.path.clone()))
            .collect();
        self.lock().browser = Some(browser);
        Ok(page)
    }

    fn export(
        &self,
        id: &str,
        mode: SaveMode,
        pick: impl FnOnce(u64) -> Reply<Option<PathBuf>>,
        cancel: Cancel,
    ) -> Reply<Option<Saved>> {
        let (image, base, backup) = {
            let s = self.lock();
            let b = s
                .browser
                .as_ref()
                .filter(|b| {
                    b.available
                        .iter()
                        .any(|(key, allowed)| key == id && *allowed == mode)
                })
                .ok_or("Select a recoverable file from the current list.")?;
            (
                s.image.clone().ok_or("Choose an image first.")?,
                b.base,
                b.backup,
            )
        };
        let id: u64 = id.parse().map_err(|_| "Invalid file ID.")?;
        let Some(destination) = pick(id)? else {
            return Ok(None);
        };
        if destination.to_str().is_none() {
            return Err("Select a path with a valid Unicode name.".into());
        }
        if destination.try_exists().map_err(|e| e.to_string())? {
            return Err("Choose a new filename. Existing files cannot be replaced.".into());
        }
        let stamp = Stamp::read(&image)?;
        if self
            .lock()
            .browser
            .as_ref()
            .is_none_or(|b| b.stamp != stamp)
        {
            return Err(CHANGED.into());
        }
        if mode == SaveMode::PartialNtfs {
            let report = match backup {
                Some(b) => filesystem::recover_partial_with_backup(
                    &image,
                    base,
                    b.into(),
                    id,
                    &destination,
                    &cancel,
                ),
                None => rescue::ntfs::recover_partial(&image, base, id, &destination, &cancel),
            }
            .map_err(|e| e.to_string())?;
            return Ok(Some(Saved {
                destination,
                sha256: report.sha256,
                partial: Some(Partial {
                    id: report.id.to_string(),
                    size: report.size.to_string(),
                    percent: report.recoverable_percent,
                    lost_bytes: report.lost_bytes.to_string(),
                }),
            }));
        }
        let sha256 = match backup {
            Some(b) => {
                filesystem::recover_with_backup(&image, base, b.into(), id, &destination, &cancel)
            }
            None => filesystem::recover(&image, base, id, &destination, &cancel),
        }
        .map_err(|e| e.to_string())?;
        Ok(Some(Saved {
            destination,
            sha256,
            partial: None,
        }))
    }
}

#[derive(Serialize)]
pub(super) struct Saved {
    destination: PathBuf,
    sha256: String,
    partial: Option<Partial>,
}

#[derive(Serialize)]
struct Partial {
    id: String,
    size: String,
    percent: u8,
    lost_bytes: String,
}

#[tauri::command]
pub(super) async fn browse(state: State<'_, Workspace>, query: Query) -> Reply<Page> {
    state
        .worker(move |ws, cancel| ws.list_page(query, cancel))
        .await
}

#[tauri::command]
pub(super) async fn extract(
    app: AppHandle,
    state: State<'_, Workspace>,
    id: String,
    mode: Option<SaveMode>,
) -> Reply<Option<Saved>> {
    let mode = mode.unwrap_or_default();
    state
        .worker(move |ws, cancel| {
            ws.export(
                &id,
                mode,
                |number| {
                    // No part of an untrusted image path enters the native picker.
                    let (title, suffix) = match mode {
                        SaveMode::Strict => ("Save recovered file under a new name", ""),
                        SaveMode::PartialNtfs => (
                            "Save partial NTFS file with missing bytes filled with zeros",
                            "-partial",
                        ),
                    };
                    app.dialog()
                        .file()
                        .set_title(title)
                        .set_file_name(format!("Rescue-{number}{suffix}.bin"))
                        .blocking_save_file()
                        .map(|path| path.into_path().map_err(|e| e.to_string()))
                        .transpose()
                },
                cancel,
            )
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    // A tiny FAT12 volume. Cluster 2 is live and cluster 3 was deleted.
    fn fixture() -> Vec<u8> {
        let mut data = vec![0; 16 * 512];
        data[11..24].copy_from_slice(&[0, 2, 1, 1, 0, 1, 16, 0, 16, 0, 0xf8, 1, 0]);
        data[510..517].copy_from_slice(&[0x55, 0xaa, 0xf8, 0xff, 0xff, 0xff, 0x0f]);
        for (i, name) in [b"LIVE    TXT", b"\xe5LD     TXT"].iter().enumerate() {
            let record = &mut data[1024 + i * 32..];
            record[..11].copy_from_slice(*name);
            record[11] = 32;
            record[26] = 2 + i as u8;
            record[28] = 3;
            data[1536 + i * 512..][..3].copy_from_slice(b"abc");
        }
        data
    }

    fn deleted() -> Query {
        Query {
            backup: None,
            partition: None,
            search: "Ld.TxT".into(),
            deleted: true,
            recoverable: true,
            page: 0,
        }
    }

    #[test]
    fn filtered_export_stays_bound_to_image_and_visible_ids() {
        let tmp = tempfile::tempdir().unwrap();
        let image = tmp.path().join("fat.img");
        fs::write(&image, fixture()).unwrap();
        let ws = Workspace::default();
        ws.lock().select_image(image.clone());
        let cancel = Cancel::default();
        let all = ws
            .list_page(
                Query {
                    search: String::new(),
                    deleted: false,
                    ..deleted()
                },
                cancel.clone(),
            )
            .unwrap();
        assert_eq!(all.total, 2);
        let page = ws.list_page(deleted(), cancel.clone()).unwrap();
        assert_eq!(page.total, 1);
        let entry = &page.rows[0];
        assert!(entry.deleted && entry.mode == Some(SaveMode::Strict));
        assert_eq!(entry.id, "1056");
        assert!(
            ws.export("1024", SaveMode::Strict, |_| panic!(), cancel.clone())
                .is_err()
        );
        assert!(
            ws.export(&entry.id, SaveMode::Strict, |_| Ok(None), cancel.clone())
                .unwrap()
                .is_none()
        );
        let destination = tmp.path().join("my-file.bin");
        let save = || {
            ws.export(
                &entry.id,
                SaveMode::Strict,
                |_| Ok(Some(destination.clone())),
                cancel.clone(),
            )
        };
        let saved = save().unwrap().unwrap();
        assert_eq!(
            saved.sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(save().is_err());
        assert_eq!(fs::read(&destination).unwrap(), b"abc");
        assert_eq!(fs::read(&image).unwrap(), fixture());
        fs::write(&image, [0; 512]).unwrap();
        let changed = ws.export(
            &entry.id,
            SaveMode::Strict,
            |_| Ok(Some(tmp.path().join("new"))),
            cancel.clone(),
        );
        assert!(matches!(changed, Err(msg) if msg == CHANGED));
        ws.lock().select_image(image);
        assert!(
            ws.export(&entry.id, SaveMode::Strict, |_| panic!(), cancel)
                .is_err()
        );
    }

    #[test]
    fn pages_keep_exact_ids_and_sizes() {
        let mut page = Page {
            filesystem: Some(Filesystem::Ntfs),
            base: "0".into(),
            rows: vec![],
            total: 0,
            has_more: false,
        };
        let query = Query {
            page: 1,
            search: String::new(),
            ..deleted()
        };
        for i in 0..=2 * PAGE {
            page.add(
                &query,
                &Entry {
                    id: u64::MAX - i as u64,
                    size: u64::MAX,
                    path: "../../<untrusted>".into(),
                    filesystem: Filesystem::Ntfs,
                    deleted: true,
                    recoverable: true,
                    recoverable_percent: Some(100),
                    lost_bytes: Some(0),
                    directory: false,
                },
            );
        }
        assert!(page.has_more);
        assert_eq!(page.rows.len(), PAGE);
        assert_eq!(page.rows[0].size, u64::MAX.to_string());
        assert_eq!(page.rows[0].id, (u64::MAX - PAGE as u64).to_string());
    }

    #[test]
    fn scan_settings_respect_free_space_and_format_filter() {
        let tmp = tempfile::tempdir().unwrap();
        let image = tmp.path().join("fat.img");
        let mut data = fixture();
        for at in [1536, 2048] {
            data[at..at + 16].copy_from_slice(b"BLENDER_v280DATA");
            data[at + 32..at + 36].copy_from_slice(b"ENDB");
        }
        // An unselected, valid GIF in the free run should be skipped.
        let gif =
            b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";
        data[2560..2560 + gif.len()].copy_from_slice(gif);
        fs::write(&image, &data).unwrap();
        let ws = Workspace::default();
        ws.lock().select_image(image.clone());
        ws.lock().parent = Some(tmp.path().to_owned());
        let report = ws
            .recover(
                crate::Settings {
                    threads: 1,
                    limit_mib: 1,
                    partial: false,
                    embedded: false,
                    extended: true,
                    photorec_compat: false,
                    formats: vec!["blend".into()],
                    fragments: true,
                    fragment_block_size: 4096,
                    unallocated: true,
                    partition: None,
                },
                Cancel::default(),
            )
            .unwrap();
        assert_eq!(report.error, None);
        assert_eq!(report.stats.fragment_block_size, 4096);
        assert_eq!(report.stats.skipped_allocated, 2048);
        assert_eq!(report.recent.len(), 1);
        assert_eq!(report.recent[0].offset, 2048);
        assert_eq!(fs::read(&image).unwrap(), data);
    }
}
