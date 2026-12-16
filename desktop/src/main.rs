#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

mod browse;
mod journal;
#[cfg(test)]
#[path = "../../tests/common/ntfs.rs"]
mod ntfs_image;
mod photorec;
mod volume;

use rescue::{Cancel, Event, Finding, Options, Stats, Verification, disk};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;

const RECENT: usize = 100;
type Reply<T> = Result<T, String>;

#[derive(Default, Clone, Serialize)]
struct Report {
    stats: Stats,
    recent: VecDeque<Finding>,
    output: Option<PathBuf>,
    error: Option<String>,
}

impl Report {
    fn record(&mut self, event: Event) {
        match event {
            Event::Progress(s) => self.stats = s,
            Event::Found(f) => {
                // A later I/O failure may prevent a final progress event.
                self.stats.files += 1;
                self.stats.fragmented += u64::from(!f.fragments.is_empty());
                self.stats.bytes += f.size;
                self.stats.in_flight_bytes = 0;
                if self.recent.len() == RECENT {
                    self.recent.pop_back();
                }
                self.recent.push_front(f);
            }
        }
    }
}

// The webview only chooses *which dialog* to show. Paths and exact u64
// partition ranges stay under native control throughout a run.
#[derive(Default)]
struct Session {
    image: Option<PathBuf>,
    parent: Option<PathBuf>,
    model: Option<PathBuf>,
    photorec_session: Option<PathBuf>,
    layout: Option<disk::Layout>,
    scopes: Vec<disk::ScanScope>,
    browser: Option<browse::Browser>,
    copy_output: Option<PathBuf>,
    running: Option<Cancel>,
    report: Report,
}

impl Session {
    fn range(&self, index: Option<usize>) -> Reply<(u64, Option<u64>)> {
        let Some(i) = index else { return Ok((0, None)) };
        let p = self
            .layout
            .as_ref()
            .and_then(|l| l.partitions.get(i))
            .ok_or("Inspect the source and select a partition again.")?;
        Ok((p.offset, Some(p.size)))
    }

    fn scope(&self, index: Option<usize>) -> Reply<Option<disk::ScanScope>> {
        index
            .map(|i| {
                self.scopes
                    .get(i)
                    .cloned()
                    .ok_or_else(|| "Inspect the source and select a partition again.".to_owned())
            })
            .transpose()
    }

    fn select_image(&mut self, path: PathBuf) {
        self.image = Some(path);
        self.photorec_session = None;
        self.layout = None;
        self.scopes.clear();
        self.browser = None;
        self.copy_output = None;
        self.report = Report::default();
    }
}

#[derive(Default, Clone)]
struct Workspace(Arc<Mutex<Session>>);

struct Task(Workspace);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.lock().running = None;
    }
}

impl Workspace {
    fn lock(&self) -> MutexGuard<'_, Session> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn enter(&self) -> Reply<(Task, Cancel)> {
        let mut s = self.lock();
        if s.running.is_some() {
            return Err("Another operation is in progress.".into());
        }
        let cancel = Cancel::default();
        s.running = Some(cancel.clone());
        Ok((Task(self.clone()), cancel))
    }

    async fn worker<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Workspace, Cancel) -> Reply<T> + Send + 'static,
    ) -> Reply<T> {
        let (guard, cancel) = self.enter()?;
        tauri::async_runtime::spawn_blocking(move || work(&guard.0, cancel))
            .await
            .map_err(|e| e.to_string())?
    }

    fn inspect(&self, sector: u32, deep: bool, cancel: Cancel) -> Reply<disk::Layout> {
        let image = {
            let mut s = self.lock();
            s.layout = None;
            s.scopes.clear();
            s.browser = None;
            s.image.clone().ok_or("Choose an image first.")?
        };
        let (layout, scopes) =
            disk::inspect_scoped(&image, sector, deep, &cancel).map_err(|e| e.to_string())?;
        let mut state = self.lock();
        state.layout = Some(layout.clone());
        state.scopes = scopes;
        Ok(layout)
    }

    fn recover(&self, config: Settings, cancel: Cancel) -> Reply<Report> {
        let (image, opts) = {
            let s = self.lock();
            (
                s.image.clone().ok_or("Choose a source image.")?,
                config.options(&s)?,
            )
        };
        self.save(true, |destination, event| {
            rescue::run(&image, Some(destination), &opts, &cancel, event).map_err(|e| e.to_string())
        })
    }

    fn save(
        &self,
        folder_before_progress: bool,
        run: impl FnOnce(&Path, &mut dyn FnMut(Event)) -> Reply<Stats>,
    ) -> Reply<Report> {
        let destination = {
            let mut s = self.lock();
            let parent = s.parent.as_ref().ok_or("Choose a destination.")?;
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|e| e.to_string())?
                .as_millis();
            let dst = parent.join(format!("Rescue-{stamp}"));
            s.report = Report::default();
            dst
        };
        let result = run(&destination, &mut |event| {
            let mut s = self.lock();
            // FAT discovery can emit progress before any folder exists.
            if folder_before_progress || matches!(event, Event::Found(_)) {
                s.report.output.get_or_insert_with(|| destination.clone());
            }
            s.report.record(event);
        });
        let mut s = self.lock();
        match result {
            Ok(stats) => {
                if !stats.cancelled {
                    s.report.output = Some(destination);
                }
                s.report.stats = stats;
            }
            Err(error) => s.report.error = Some(error),
        }
        Ok(s.report.clone())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    threads: usize,
    limit_mib: u32,
    partial: bool,
    embedded: bool,
    extended: bool,
    #[serde(default)]
    photorec_compat: bool,
    formats: Vec<String>,
    fragments: bool,
    fragment_block_size: u64,
    unallocated: bool,
    partition: Option<usize>,
}

impl Settings {
    fn options(&self, s: &Session) -> Reply<Options> {
        if !(1..=32).contains(&self.threads) || self.limit_mib == 0 {
            return Err("Use 1–32 threads and a positive file size limit.".into());
        }
        let (offset, length) = s.range(self.partition)?;
        Ok(Options {
            offset,
            length,
            scope: s.scope(self.partition)?,
            formats: self.formats.clone(),
            fragments: self.fragments,
            fragment_block_size: self.fragment_block_size,
            unallocated: self.unallocated,
            threads: self.threads,
            max_file_size: u64::from(self.limit_mib) << 20,
            partial: self.partial,
            embedded: self.embedded,
            extended: self.extended,
            photorec_compat: self.photorec_compat,
            ai_model: s.model.clone(),
            ..Options::default()
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Target {
    Image,
    Destination,
    Model,
    Session,
}

#[tauri::command]
async fn choose(
    app: AppHandle,
    state: State<'_, Workspace>,
    target: Target,
) -> Reply<Option<String>> {
    state
        .worker(move |ws, _| {
            let dialog = app.dialog().file();
            let selected = match target {
                Target::Image => dialog
                    .set_title("Select a disk image (raw, E01, Ex01 or S01)")
                    .blocking_pick_file(),
                Target::Destination => dialog
                    .set_title("Select a parent folder for the recovered files")
                    .blocking_pick_folder(),
                Target::Session => dialog
                    .set_title("Select a saved PhotoRec session (photorec.ses)")
                    .blocking_pick_file(),
                Target::Model => dialog
                    .set_title("Select a local Rescue model")
                    .blocking_pick_file(),
            };
            let Some(file) = selected else {
                return Ok(None);
            };
            let path = file.into_path().map_err(|e| e.to_string())?;
            let display = path
                .to_str()
                .ok_or("Select a path with a valid Unicode name.")?
                .to_owned();
            let mut s = ws.lock();
            match target {
                Target::Image => s.select_image(path),
                Target::Destination => s.parent = Some(path),
                Target::Model => s.model = Some(path),
                Target::Session => s.photorec_session = Some(path),
            }
            Ok(Some(display))
        })
        .await
}

#[tauri::command]
fn clear_model(state: State<'_, Workspace>) -> Reply<()> {
    let (_task, _) = state.enter()?;
    state.lock().model = None;
    Ok(())
}

#[tauri::command]
async fn inspect(state: State<'_, Workspace>, sector: u32, deep: bool) -> Reply<disk::Layout> {
    state
        .worker(move |ws, cancel| ws.inspect(sector, deep, cancel))
        .await
}

#[tauri::command]
async fn recover(state: State<'_, Workspace>, settings: Settings) -> Reply<Report> {
    state
        .worker(move |ws, cancel| ws.recover(settings, cancel))
        .await
}

#[tauri::command]
fn progress(state: State<'_, Workspace>) -> Report {
    state.lock().report.clone()
}

#[tauri::command]
fn cancel(state: State<'_, Workspace>) {
    if let Some(flag) = &state.lock().running {
        flag.cancel();
    }
}

#[tauri::command]
fn catalog(extended: bool) -> Vec<rescue::Format> {
    rescue::supported_formats(extended)
}

#[tauri::command]
fn default_threads() -> usize {
    Options::default().threads
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum VerifyTarget {
    Scan,
    Copy,
    Folder,
}

#[tauri::command]
async fn verify(
    app: AppHandle,
    state: State<'_, Workspace>,
    target: VerifyTarget,
) -> Reply<Option<(PathBuf, Verification)>> {
    state
        .worker(move |ws, cancel| {
            let path = match target {
                VerifyTarget::Copy => ws
                    .lock()
                    .copy_output
                    .clone()
                    .ok_or("No filesystem copy yet.")?,
                VerifyTarget::Scan => ws
                    .lock()
                    .report
                    .output
                    .clone()
                    .ok_or("No recovery folder yet.")?,
                VerifyTarget::Folder => {
                    let Some(p) = app
                        .dialog()
                        .file()
                        .set_title("Choose a recovery folder with manifest.jsonl")
                        .blocking_pick_folder()
                    else {
                        return Ok(None);
                    };
                    p.into_path().map_err(|e| e.to_string())?
                }
            };
            let result = match target {
                VerifyTarget::Copy => rescue::filesystem::verify_copy(&path, &cancel),
                _ => rescue::verify_with_cancel(&path, &cancel),
            }
            .map_err(|e| {
                if cancel.cancelled() {
                    "Verification cancelled.".into()
                } else {
                    e.to_string()
                }
            })?;
            Ok(Some((path, result)))
        })
        .await
}

// The release check exercises a real webview and both catalog IPC calls.
// A distinct exit status distinguishes readiness from a closed window.
#[tauri::command]
fn ui_ready(app: AppHandle) {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--check-ui")) {
        app.exit(42);
    }
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Workspace::default())
        .invoke_handler(tauri::generate_handler![
            ui_ready,
            choose,
            clear_model,
            inspect,
            browse::browse,
            browse::extract,
            browse::copy::copy_tree,
            journal::replay_journal,
            volume::volume_bounds,
            volume::volume_tool,
            catalog,
            photorec::script_summary,
            photorec::preview_batch,
            photorec::recover_batch,
            recover,
            progress,
            cancel,
            default_threads,
            verify
        ])
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                // Let the worker finish publishing committed results.
                if let Some(flag) = &window.state::<Workspace>().lock().running {
                    flag.cancel();
                    api.prevent_close();
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("failed to start Rescue");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        Settings {
            threads: 2,
            limit_mib: 1,
            partial: false,
            embedded: false,
            extended: true,
            photorec_compat: false,
            formats: vec![],
            fragments: false,
            fragment_block_size: 512,
            unallocated: false,
            partition: None,
        }
    }

    #[test]
    fn photorec_estimates_and_suffixes_require_explicit_opt_in() {
        let root = tempfile::tempdir().unwrap();
        let image = root.path().join("signatures.img");
        let mut data = vec![0; 65536];
        // A zero-sided FDS image only passes the compatibility reader.
        data[..4].copy_from_slice(b"FDS\x1a");
        data[512..520].copy_from_slice(b"\0\0\0\x01Bud1");
        std::fs::write(&image, &data).unwrap();
        let ws = Workspace::default();
        ws.lock().select_image(image.clone());
        for compat in [false, true] {
            let parent = tempfile::tempdir().unwrap();
            ws.lock().parent = Some(parent.path().into());
            let config = Settings {
                extended: !compat,
                photorec_compat: compat,
                formats: vec!["fds".into(), "dsstore".into()],
                ..settings()
            };
            let result = ws.recover(config, Cancel::default()).unwrap();
            assert_eq!(result.error, None);
            assert!(rescue::verify(&result.output.unwrap()).unwrap().ok());
            assert_eq!(result.recent.len(), if compat { 2 } else { 1 });
            assert_eq!(
                result.recent[0].extension,
                if compat { "DS_Store" } else { "dsstore" }
            );
            if compat {
                assert_eq!(result.recent[1].extension, "fds");
                assert_eq!(result.recent[1].integrity, rescue::Integrity::Estimated);
            }
        }
        assert_eq!(std::fs::read(image).unwrap(), data);
    }

    #[test]
    fn single_worker_cancel_and_history_bound() {
        let ws = Workspace::default();
        let (task, flag) = ws.enter().unwrap();
        assert!(ws.enter().is_err());
        ws.lock().running.as_ref().unwrap().cancel();
        assert!(flag.cancelled());
        drop(task);
        assert!(!ws.enter().unwrap().1.cancelled());
        let mut report = Report::default();
        for offset in 0..115 {
            report.record(Event::Found(Finding {
                offset,
                size: 1,
                extension: "txt".into(),
                integrity: rescue::Integrity::Estimated,
                filename: None,
                sha256: None,
                prediction: None,
                fragments: vec![],
            }));
        }
        assert_eq!(report.recent.len(), RECENT);
        assert_eq!(report.recent[0].offset, 114);
        assert_eq!(report.recent[99].offset, 15);
    }

    #[test]
    fn failed_reinspection_and_new_image_invalidate_cached_state() {
        let ws = Workspace::default();
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("first.img");
        std::fs::write(&image, [0u8; 4096]).unwrap();
        ws.lock().select_image(image);
        ws.inspect(512, false, Cancel::default()).unwrap();
        assert!(ws.lock().layout.is_some());
        assert!(ws.inspect(3, false, Cancel::default()).is_err());
        assert!(ws.lock().layout.is_none());
        ws.inspect(512, false, Cancel::default()).unwrap();
        let mut s = ws.lock();
        s.report.stats.files = 4;
        s.report.output = Some(dir.path().join("previous"));
        s.select_image(dir.path().join("second.img"));
        assert!(s.layout.is_none());
        assert_eq!(s.report.stats.files, 0);
        assert!(s.report.output.is_none());
    }

    #[test]
    fn recover_and_verify_a_partition_without_touching_input() {
        let root = tempfile::tempdir().unwrap();
        let image = root.path().join("fixture.img");
        let gif =
            b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";
        let mut data = vec![0; 1024];
        data[..gif.len()].copy_from_slice(gif);
        data[512..512 + gif.len()].copy_from_slice(gif);
        data[510..512].copy_from_slice(&[0x55, 0xaa]);
        data[450] = 0x83;
        data[454] = 1;
        data[458] = 1;
        std::fs::write(&image, &data).unwrap();
        let ws = Workspace::default();
        {
            let mut s = ws.lock();
            s.image = Some(image.clone());
            s.parent = Some(root.path().into());
        }
        ws.inspect(512, false, Cancel::default()).unwrap();
        let mut config = settings();
        config.partition = Some(1);
        assert!(config.options(&ws.lock()).is_err());
        config.partition = Some(0);
        let result = ws.recover(config, Cancel::default()).unwrap();
        assert_eq!(result.error, None);
        assert_eq!(result.stats.files, 1);
        assert_eq!(result.recent[0].offset, 512);
        let output = result.output.unwrap();
        assert!(rescue::verify(&output).unwrap().ok());
        std::fs::write(
            output.join(result.recent[0].filename.as_ref().unwrap()),
            b"bad",
        )
        .unwrap();
        assert!(!rescue::verify(&output).unwrap().ok());
        assert_eq!(std::fs::read(image).unwrap(), data);
    }
}
