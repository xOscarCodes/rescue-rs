//! Recursive filesystem exports are independent of the carving report.
use super::{CHANGED, Reply, Stamp, Workspace};
use rescue::{
    Cancel,
    filesystem::{self, CopyOptions, CopyRecord, CopySummary},
};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, State, ipc::Channel};
use tauri_plugin_dialog::DialogExt;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Scope {
    Volume,
    Directory { row: usize, id: String },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CopyRequest {
    scope: Scope,
    deleted_only: bool,
    max_files: u32,
    max_mib: Option<u32>,
}

#[derive(Default, Clone, Serialize)]
pub(crate) struct Copied {
    files: u64,
    bytes: u64,
}

#[derive(Serialize)]
pub(crate) struct CopyResult {
    destination: PathBuf,
    summary: CopySummary,
}

impl Workspace {
    fn copy_tree(
        &self,
        req: CopyRequest,
        pick: impl FnOnce() -> Reply<Option<PathBuf>>,
        cancel: Cancel,
        mut progress: impl FnMut(Copied),
    ) -> Reply<Option<CopyResult>> {
        if req.max_files == 0 || req.max_mib == Some(0) {
            return Err("Enter positive whole numbers for the copy limits.".into());
        }
        let (image, base, backup, path) = {
            let s = self.lock();
            let stale = "Browse the volume and select a folder again.";
            let b = s.browser.as_ref().ok_or(stale)?;
            let path = match req.scope {
                Scope::Volume => "/".to_string(),
                Scope::Directory { row, id } => b
                    .directories
                    .iter()
                    .find(|(index, number, _)| row == *index && id == *number)
                    .map(|(_, _, path)| path.clone())
                    .ok_or(stale)?,
            };
            (s.image.clone().ok_or(stale)?, b.base, b.backup, path)
        };
        let options = CopyOptions {
            path,
            deleted_only: req.deleted_only,
            max_files: req.max_files.into(),
            max_bytes: req.max_mib.map_or(u64::MAX, |mib| u64::from(mib) << 20),
        };
        let Some(parent) = pick()? else {
            return Ok(None);
        };
        let stamp = Stamp::read(&image)?;
        if self
            .lock()
            .browser
            .as_ref()
            .is_none_or(|b| b.stamp != stamp)
        {
            return Err(CHANGED.into());
        }
        if parent.to_str().is_none() {
            return Err("Select a path with a valid Unicode name.".into());
        }
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?;
        let destination = parent.join(format!("Rescue-files-{}", time.as_millis()));
        let mut count = Copied::default();
        let mut last = Instant::now();
        let visit = |r: CopyRecord| {
            count.files += 1;
            count.bytes += r.entry.size;
            if count.files == 1 || last.elapsed() >= Duration::from_millis(250) {
                progress(count.clone());
                last = Instant::now();
            }
        };
        let result = match backup {
            Some(b) => filesystem::copy_with_backup(
                &image,
                base,
                b.into(),
                &destination,
                &options,
                &cancel,
                visit,
            ),
            None => filesystem::copy(&image, base, &destination, &options, &cancel, visit),
        };
        let summary = result.map_err(|e| {
            let reason = if cancel.cancelled() {
                "Copy cancelled.".into()
            } else {
                e.to_string()
            };
            if count.files == 0 {
                reason
            } else {
                format!(
                    "{reason}\nIncomplete copy · {} files saved in {}",
                    count.files,
                    destination.display()
                )
            }
        })?;
        self.lock().copy_output = Some(destination.clone());
        Ok(Some(CopyResult {
            destination,
            summary,
        }))
    }
}

#[tauri::command]
pub(crate) async fn copy_tree(
    app: AppHandle,
    state: State<'_, Workspace>,
    request: CopyRequest,
    progress: Channel<Copied>,
) -> Reply<Option<CopyResult>> {
    state
        .worker(move |ws, cancel| {
            ws.copy_tree(
                request,
                || {
                    app.dialog()
                        .file()
                        .set_title("Select a parent folder for the filesystem copy")
                        .blocking_pick_folder()
                        .map(|p| p.into_path().map_err(|e| e.to_string()))
                        .transpose()
                },
                cancel,
                |count| {
                    let _ = progress.send(count);
                },
            )
        })
        .await
}

#[cfg(test)]
#[allow(dead_code)]
#[path = "../../../tests/common/boot.rs"]
mod fixture;

#[cfg(test)]
mod tests {
    use super::super::{BackupRequest, Query, SaveMode};
    use super::{fixture::*, *};
    use std::fs;

    // FAT32 with two allocated files and one deleted file. The directory and
    // its same-prefix sibling at the root must remain separate copy scopes.
    fn image() -> Vec<u8> {
        let mut d = fat32(SS, 6);
        for table in [48, 49] {
            for cluster in 3..=5 {
                put32(&mut d, SS * table + cluster * 4, 0x0fff_ffff);
            }
        }
        for (slot, name, cluster) in [
            (50 * SS, b"DOCS       ", 3),
            (50 * SS + 32, b"DOCS    TXT", 4),
            (51 * SS, b"LIVE    TXT", 5),
            (51 * SS + 32, b"\xe5LD     TXT", 6),
        ] {
            d[slot..slot + 11].copy_from_slice(name);
            d[slot + 26] = cluster;
            if cluster == 3 {
                d[slot + 11] = 0x10;
            } else {
                d[slot + 11] = 0x20;
                d[slot + 28] = 1;
                d[(48 + usize::from(cluster)) * SS] = cluster;
            }
        }
        d
    }

    fn query() -> Query {
        Query {
            backup: None,
            partition: None,
            deleted: false,
            recoverable: false,
            page: 0,
            search: String::new(),
        }
    }

    fn request() -> CopyRequest {
        CopyRequest {
            scope: Scope::Volume,
            deleted_only: false,
            max_files: 100,
            max_mib: Some(1),
        }
    }

    #[test]
    fn folder_scope_is_bound_to_visible_directory_and_image() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("fat.img");
        let bytes = image();
        fs::write(&src, &bytes).unwrap();
        let ws = Workspace::default();
        ws.lock().select_image(src.clone());
        let cancel = Cancel::default();
        let page = ws.list_page(query(), cancel.clone()).unwrap();
        let folder = page.rows.iter().position(|r| r.directory).unwrap();
        let req = |row: usize| CopyRequest {
            scope: Scope::Directory {
                row,
                id: page.rows[row].id.clone(),
            },
            deleted_only: true,
            ..request()
        };
        let no_pick = |row| ws.copy_tree(req(row), || panic!(), cancel.clone(), |_| panic!());
        assert!(no_pick(page.rows.iter().position(|r| !r.directory).unwrap()).is_err());
        let pick = || Ok(Some(tmp.path().to_owned()));
        let result = ws
            .copy_tree(req(folder), pick, cancel.clone(), |p| {
                assert_eq!(p.files, 1)
            })
            .unwrap()
            .unwrap();
        assert_eq!(result.summary.files, 1);
        let manifest = fs::read_to_string(result.destination.join("manifest.jsonl")).unwrap();
        assert!(manifest.contains("/DOCS/") && manifest.contains("\"deleted\":true"));
        assert!(
            filesystem::verify_copy(&result.destination, &cancel)
                .unwrap()
                .ok()
        );
        assert_eq!(ws.lock().copy_output.as_ref(), Some(&result.destination));
        assert!(ws.lock().report.output.is_none());
        assert_eq!(fs::read(&src).unwrap(), bytes);
        ws.list_page(
            Query {
                deleted: true,
                ..query()
            },
            cancel.clone(),
        )
        .unwrap();
        assert!(no_pick(folder).is_err());
        let changed = ws.copy_tree(
            request(),
            || {
                fs::write(&src, b"changed").unwrap();
                pick()
            },
            cancel.clone(),
            |_| panic!(),
        );
        assert!(matches!(changed, Err(e) if e == CHANGED));
        ws.lock().select_image(src);
        assert!(ws.lock().copy_output.is_none());
        assert!(no_pick(folder).is_err());
    }

    #[test]
    fn cancelled_copy_keeps_only_finished_files_and_no_summary() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("fat.img");
        fs::write(&src, image()).unwrap();
        let ws = Workspace::default();
        ws.lock().select_image(src);
        let cancel = Cancel::default();
        ws.list_page(query(), cancel.clone()).unwrap();
        assert!(
            ws.copy_tree(request(), || Ok(None), cancel.clone(), |_| panic!())
                .unwrap()
                .is_none()
        );
        let error = ws
            .copy_tree(
                request(),
                || Ok(Some(tmp.path().into())),
                cancel.clone(),
                |p| {
                    assert_eq!(p.files, 1);
                    cancel.cancel();
                },
            )
            .err()
            .unwrap();
        let dest = fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.is_dir())
            .unwrap();
        assert!(error.contains(dest.to_str().unwrap()));
        assert!(!dest.join("summary.json").exists());
        assert!(ws.lock().copy_output.is_none());
        let verify = filesystem::verify_copy(&dest, &Cancel::default()).unwrap();
        assert_eq!(verify.checked, 1);
        assert!(!verify.ok());
    }

    #[test]
    fn batch_copy_skips_partial_ntfs_streams() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("ntfs.img");
        fs::write(&src, super::super::partial_tests::image()).unwrap();
        let ws = Workspace::default();
        ws.lock().select_image(src);
        let cancel = Cancel::default();
        ws.list_page(query(), cancel.clone()).unwrap();
        let result = ws
            .copy_tree(request(), || Ok(Some(tmp.path().into())), cancel, |_| {})
            .unwrap()
            .unwrap();
        assert_eq!((result.summary.files, result.summary.skipped), (1, 2));
        assert_eq!(
            fs::read(result.destination.join("files/readme.txt")).unwrap(),
            b"complete"
        );
    }

    #[test]
    fn backup_geometry_scopes_cache_recovery_and_limited_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("fat.img");
        let mut d = image();
        d[..SS].fill(0);
        fs::write(&src, &d).unwrap();
        let ws = Workspace::default();
        ws.lock().select_image(src.clone());
        let cancel = Cancel::default();
        let backup = |length: usize| Query {
            backup: Some(BackupRequest {
                offset: "0".into(),
                length: length.to_string(),
                sector: SS as u32,
            }),
            ..query()
        };
        let page = ws.list_page(backup(d.len()), cancel.clone()).unwrap();
        let file = page
            .rows
            .iter()
            .find(|r| r.path == "/DOCS/LIVE.TXT")
            .unwrap();
        let dest = tmp.path().join("single");
        ws.export(
            &file.id,
            SaveMode::Strict,
            |_| Ok(Some(dest.clone())),
            cancel.clone(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(fs::read(dest).unwrap(), [5]);
        let req = CopyRequest {
            max_files: 1,
            ..request()
        };
        let result = ws
            .copy_tree(req, || Ok(Some(tmp.path().into())), cancel.clone(), |_| {})
            .unwrap()
            .unwrap();
        assert_eq!((result.summary.files, result.summary.skipped), (1, 2));
        assert!(result.summary.limited);
        assert!(
            rescue::verify_with_cancel(&result.destination, &cancel)
                .unwrap()
                .ok()
        );
        assert_eq!(fs::read(src).unwrap(), d);
        assert!(ws.list_page(backup(d.len() - SS), cancel.clone()).is_err());
        assert!(
            ws.export(&file.id, SaveMode::Strict, |_| panic!(), cancel.clone())
                .is_err()
        );
        assert!(ws.list_page(backup(d.len() + SS), cancel.clone()).is_err());
        ws.list_page(backup(d.len()), cancel.clone()).unwrap();
        assert!(ws.list_page(query(), cancel).is_err());
    }
}
