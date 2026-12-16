//! PhotoRec input supplies search selections only. All paths stay with the
//! native pickers. Preview and export validate the same request independently.
use super::{Reply, Report, Workspace};
use rescue::{Cancel, Event, Options, Stats, photorec_cmd, photorec_session};
use serde::Deserialize;
use std::path::Path;
use tauri::{State, ipc::Channel};

// Reject paths, unrelated filters and mixed selections at the IPC boundary.
#[derive(Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
enum Selection {
    Session { compat: bool },
    Script { command: String, compat: bool },
    Fat { require_map: bool },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    selection: Selection,
    partition: Option<usize>,
    sector: u32,
    limit_mib: u32,
    max_files: u32,
    total_mib: Option<u32>,
}

fn parse_script(command: &str, compat: bool) -> Reply<photorec_cmd::Command> {
    let cmd = photorec_cmd::parse(command).map_err(|e| e.to_string())?;
    if cmd.unformat
        && (compat
            || command
                .split(',')
                .any(|word| matches!(word, "fileopt" | "blocksize" | "options")))
    {
        return Err("Remove carving options, file filters, block size and compatibility for FAT directory recovery.".into());
    }
    Ok(cmd)
}

// Syntax review only. No media access while editing. Both preview and save
// parse again and resolve the actual slot on the selected image.
#[tauri::command]
pub(super) fn script_summary(command: &str, compat: bool) -> Reply<String> {
    let cmd = parse_script(command, compat)?;
    let opts = &cmd.options;
    let mut parts = vec![match (cmd.scheme.as_deref(), cmd.partition) {
        (Some("none"), _) | (_, Some(255)) => "Whole image".to_owned(),
        (scheme, slot) => format!(
            "{} · {}",
            scheme.map_or("Auto table".into(), str::to_ascii_uppercase),
            slot.map_or("Default partition".into(), |n| format!("Slot {n}"))
        ),
    }];
    if let Some(n) = cmd.geometry.sector_size {
        parts.push(format!("{n} B search sectors"));
    }
    if let Some(n) = cmd.start_sector {
        parts.push(format!("Start sector {n}"));
    }
    if opts.unallocated {
        parts.push("Free space only".into());
    }
    if cmd.unformat {
        parts.push("FAT directory recovery".into());
    } else {
        parts.push(if opts.formats.len() <= 6 {
            format!("Types · {}", opts.formats.join(", "))
        } else {
            format!("{} format keys", opts.formats.len())
        });
        if let Some(n) = cmd.block_size {
            parts.push(format!("{n} B blocks"));
        }
        for (on, text) in [
            (opts.ext_selection.is_some(), "Selected ext groups"),
            (opts.fragments, "Fragment search"),
            (opts.partial, "Keep partial files"),
            (opts.paranoid_no, "Block estimates"),
            (compat, "Compatibility estimates"),
        ] {
            if on {
                parts.push(text.into());
            }
        }
    }
    Ok(parts.join(" · "))
}

impl Request {
    fn run(
        &self,
        ws: &Workspace,
        output: Option<&Path>,
        cancel: &Cancel,
        event: &mut dyn FnMut(Event),
    ) -> Reply<Stats> {
        if !matches!(self.sector, 512 | 1024 | 2048 | 4096) {
            return Err("Unsupported logical sector size.".into());
        }
        if self.limit_mib == 0 || self.max_files == 0 || self.total_mib == Some(0) {
            return Err("Set each limit to a positive whole number.".into());
        }
        if self.partition.is_some() && !matches!(self.selection, Selection::Fat { .. }) {
            return Err("Select Whole image first. PhotoRec chooses its own partition.".into());
        }
        let image = ws.lock().image.clone().ok_or("Choose a source image.")?;
        let mut opts = match &self.selection {
            Selection::Session { compat } => Options {
                photorec_compat: *compat,
                ..Options::default()
            },
            Selection::Script { command, compat } => {
                let cmd = parse_script(command, *compat)?;
                let mut opts = cmd
                    .resolve(&image, self.sector, cancel)
                    .map_err(|e| e.to_string())?;
                opts.photorec_compat = *compat;
                opts
            }
            Selection::Fat { require_map } => {
                // Use the same snapshot-bound scopes as ordinary scans. Resolve
                // whole media through the library for the logical size of EWF.
                let mut opts = if self.partition.is_some() {
                    let s = ws.lock();
                    let (offset, length) = s.range(self.partition)?;
                    Options {
                        offset,
                        length,
                        scope: s.scope(self.partition)?,
                        unformat_sector: Some(self.sector),
                        ..Options::default()
                    }
                } else {
                    photorec_cmd::parse("partition_none,search,status=unformat")
                        .and_then(|cmd| cmd.resolve(&image, self.sector, cancel))
                        .map_err(|e| e.to_string())?
                };
                opts.unallocated = *require_map;
                opts
            }
        };
        opts.max_file_size = u64::from(self.limit_mib) << 20;
        opts.max_files = self.max_files.into();
        opts.max_output_bytes = self.total_mib.map_or(u64::MAX, |n| u64::from(n) << 20);
        let result = if matches!(self.selection, Selection::Session { .. }) {
            let saved = ws
                .lock()
                .photorec_session
                .clone()
                .ok_or("Choose a saved session.")?;
            photorec_session::run(&image, &saved, self.sector, output, &opts, cancel, event)
        } else {
            rescue::run(&image, output, &opts, cancel, event)
        };
        result.map_err(|e| e.to_string())
    }

    fn recover(&self, ws: &Workspace, cancel: &Cancel) -> Reply<Report> {
        ws.save(false, |destination, event| {
            match self.run(ws, Some(destination), cancel, event) {
                Err(reason) if cancel.cancelled() && reason == "cancelled" => Ok(Stats {
                    cancelled: true,
                    ..Stats::default()
                }),
                result => result,
            }
        })
    }
}

#[tauri::command]
pub(super) async fn preview_batch(
    state: State<'_, Workspace>,
    request: Request,
    progress: Channel<Stats>,
) -> Reply<Stats> {
    state
        .worker(move |ws, cancel| {
            request
                .run(ws, None, &cancel, &mut |event| {
                    if let Event::Progress(stats) = event
                        && progress.send(stats).is_err()
                    {
                        cancel.cancel();
                    }
                })
                .map_err(|e| {
                    if cancel.cancelled() {
                        "Preview cancelled.".into()
                    } else {
                        e
                    }
                })
        })
        .await
}

#[tauri::command]
pub(super) async fn recover_batch(state: State<'_, Workspace>, request: Request) -> Reply<Report> {
    state
        .worker(move |ws, cancel| request.recover(ws, &cancel))
        .await
}

#[cfg(test)]
mod tests;
