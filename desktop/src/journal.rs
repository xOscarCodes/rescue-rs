//! Replay one selected volume's journal on a fresh copy of the entire disk.
use super::{Reply, Workspace};
use rescue::{
    Cancel,
    filesystem::{self, JournalReport},
};
use serde::Serialize;
use std::{io::ErrorKind, path::PathBuf};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

#[derive(Serialize)]
pub(super) struct CopyReport {
    destination: PathBuf,
    journal: Option<PathBuf>,
    report: JournalReport,
}

enum Picker {
    ExternalJournal,
    Destination,
}

impl Workspace {
    fn replay(
        &self,
        partition: Option<usize>,
        external: bool,
        mut pick: impl FnMut(Picker) -> Reply<Option<PathBuf>>,
        cancel: Cancel,
    ) -> Reply<Option<CopyReport>> {
        let (image, scope) = {
            let s = self.lock();
            (
                s.image.clone().ok_or("Choose an image first.")?,
                s.scope(partition)?,
            )
        };
        // Both choices belong to this worker only. Dismissing either picker
        // drops the other choice and never falls back to an internal log.
        let mut choose = |which| {
            if cancel.cancelled() {
                return Err("Journal replay cancelled.".to_owned());
            }
            let path = pick(which)?;
            if path.as_ref().is_some_and(|p| p.to_str().is_none()) {
                return Err("Select a path with a valid Unicode name.".into());
            }
            Ok(path)
        };
        let journal = if external {
            let Some(path) = choose(Picker::ExternalJournal)? else {
                return Ok(None);
            };
            Some(path)
        } else {
            None
        };
        let Some(destination) = choose(Picker::Destination)? else {
            return Ok(None);
        };
        let result = match scope {
            Some(scope) => filesystem::replay_selected(
                &image,
                journal.as_deref(),
                &destination,
                &scope,
                &cancel,
            ),
            None => {
                filesystem::replay_range(&image, journal.as_deref(), &destination, 0, None, &cancel)
            }
        };
        let report = result.map_err(|e| match e.kind() {
            _ if cancel.cancelled() => "Journal replay cancelled.".into(),
            ErrorKind::AlreadyExists => {
                "Choose a new filename. Existing files cannot be replaced.".into()
            }
            ErrorKind::StorageFull => {
                "Choose a drive with space for the entire raw disk image.".into()
            }
            ErrorKind::InvalidData | ErrorKind::InvalidInput | ErrorKind::Unsupported => {
                let guidance = if external {
                    "Choose an ext3 or ext4 volume and its matching raw journal from the same snapshot."
                } else {
                    "Use an internal ext3, ext4, HFS+ or HFSX journal. For a separate ext3 or ext4 log, select the external journal option."
                };
                format!("{e}. {guidance}")
            }
            _ => format!("Could not replay the journal. Check the inputs and destination. {e}"),
        })?;
        Ok(Some(CopyReport {
            destination,
            journal,
            report,
        }))
    }
}

#[tauri::command]
pub(super) async fn replay_journal(
    app: AppHandle,
    state: State<'_, Workspace>,
    partition: Option<usize>,
    external: bool,
) -> Reply<Option<CopyReport>> {
    state
        .worker(move |ws, cancel| {
            ws.replay(
                partition,
                external,
                |which| {
                    let dialog = app.dialog().file();
                    match which {
                        Picker::ExternalJournal => dialog
                            .set_title("Choose the matching raw ext3 or ext4 journal image")
                            .blocking_pick_file(),
                        Picker::Destination => dialog
                            .set_title("Save a full raw disk copy under a new name")
                            .set_file_name("Rescue-replayed.img")
                            .blocking_save_file(),
                    }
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

    fn seal(header: &mut [u8], offset: usize) {
        let sum = !header
            .iter()
            .fold(0u32, |n, b| (n << 8) ^ n.wrapping_add(u32::from(*b)));
        header[offset..offset + 4].copy_from_slice(&sum.to_be_bytes());
    }

    // A partition starting at sector two. Its journal writes sector six.
    fn disk() -> Vec<u8> {
        let mut disk = vec![0; 19 * 512];
        disk[450] = 0xaf;
        disk[454] = 2;
        disk[458] = 16;
        disk[510..512].copy_from_slice(&[0x55, 0xaa]);
        disk[18 * 512..].fill(0xab);
        let volume = &mut disk[1024..];
        let header = &mut volume[1024..];
        header[..4].copy_from_slice(b"H+\0\x04");
        header[4..8].copy_from_slice(&0x2000u32.to_be_bytes());
        header[12..16].copy_from_slice(&4u32.to_be_bytes());
        header[40..44].copy_from_slice(&512u32.to_be_bytes());
        header[44..48].copy_from_slice(&16u32.to_be_bytes());
        let info = &mut volume[2048..];
        info[..4].copy_from_slice(&1u32.to_be_bytes());
        info[36..44].copy_from_slice(&4096u64.to_be_bytes());
        info[44..52].copy_from_slice(&2048u64.to_be_bytes());
        let journal = &mut volume[4096..4096 + 44];
        journal[..4].copy_from_slice(b"JNLx");
        journal[4..8].copy_from_slice(&0x12345678u32.to_be_bytes());
        journal[8..16].copy_from_slice(&512u64.to_be_bytes());
        journal[16..24].copy_from_slice(&1536u64.to_be_bytes());
        journal[24..32].copy_from_slice(&2048u64.to_be_bytes());
        journal[32..36].copy_from_slice(&512u32.to_be_bytes());
        journal[40..44].copy_from_slice(&512u32.to_be_bytes());
        seal(journal, 36);
        let list = &mut volume[4608..5120];
        list[..2].copy_from_slice(&31u16.to_be_bytes());
        list[2..4].copy_from_slice(&2u16.to_be_bytes());
        list[4..8].copy_from_slice(&1024u32.to_be_bytes());
        list[12..16].copy_from_slice(&2u32.to_be_bytes());
        list[32..40].copy_from_slice(&6u64.to_be_bytes());
        list[40..44].copy_from_slice(&512u32.to_be_bytes());
        seal(&mut list[..32], 8);
        volume[5120..5632].fill(0xaa);
        disk
    }

    #[test]
    fn changed_image_during_save_and_short_partition_are_rejected() {
        let ws = Workspace::default();
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("source.img");
        let copy = dir.path().join("copy.img");
        ws.lock().select_image(src.clone());
        let cancel = Cancel::default();
        for short in [true, false] {
            let mut bytes = disk();
            if short {
                bytes[458..462].copy_from_slice(&15_u32.to_le_bytes());
            }
            fs::write(&src, &bytes).unwrap();
            ws.inspect(512, false, cancel.clone()).unwrap();
            let pick = |_| {
                if !short {
                    bytes.extend_from_slice(&[0; 512]);
                    fs::write(&src, &bytes).unwrap();
                }
                Ok(Some(copy.clone()))
            };
            assert!(ws.replay(Some(0), false, pick, cancel.clone()).is_err());
            assert!(!copy.exists());
        }
    }

    #[test]
    fn replay_uses_inspected_offset_and_a_fresh_picker_each_time() {
        let ws = Workspace::default();
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.img");
        let copy = dir.path().join("copy.img");
        let cancel = Cancel::default();
        let pick = |which| {
            assert!(matches!(which, Picker::Destination));
            Ok(Some(copy.clone()))
        };
        fs::write(&source, disk()).unwrap();
        assert!(
            ws.replay(None, false, |_| panic!(), cancel.clone())
                .is_err()
        );
        ws.lock().select_image(source.clone());
        ws.inspect(512, false, cancel.clone()).unwrap();
        assert!(
            ws.replay(Some(1), false, |_| panic!(), cancel.clone())
                .is_err()
        );
        assert!(ws.replay(None, false, pick, cancel.clone()).is_err());
        assert!(
            ws.replay(Some(0), false, |_| Ok(None), cancel.clone())
                .unwrap()
                .is_none()
        );
        let stop = Cancel::default();
        stop.cancel();
        assert!(ws.replay(Some(0), false, pick, stop).is_err());
        assert!(!copy.exists());
        let saved = ws
            .replay(Some(0), false, pick, cancel.clone())
            .unwrap()
            .unwrap();
        assert!(
            matches!(saved.report, JournalReport::Hfs(r) if (r.transactions, r.blocks, r.unchecked_blocks) == (1, 1, 1))
        );
        assert_eq!(saved.destination, copy);
        assert_eq!(saved.journal, None);
        let bytes = fs::read(&copy).unwrap();
        assert_eq!(bytes.len(), disk().len());
        assert_eq!(&bytes[..1024], &disk()[..1024]);
        assert_eq!(&bytes[4096..4608], &[0xaa; 512]);
        assert_eq!(&bytes[18 * 512..], &[0xab; 512]);
        fs::write(&copy, b"existing").unwrap();
        assert!(ws.replay(Some(0), false, pick, cancel).is_err());
        assert_eq!(fs::read(&copy).unwrap(), b"existing");
        assert_eq!(ws.lock().image.as_ref(), Some(&source));
        assert_eq!(fs::read(&source).unwrap(), disk());
    }

    // ext3 starts at sector two. A separate 8 KiB journal_dev contains a
    // descriptor, a write to filesystem block 16 and a matching commit.
    fn external_pair() -> (Vec<u8>, Vec<u8>) {
        let mut image = vec![0; 35 * 1024];
        image[450] = 0x83;
        image[454] = 2;
        image[458] = 66;
        image[510..512].copy_from_slice(&[0x55, 0xaa]);
        image[34 * 1024..].fill(0xdd);
        let fs = &mut image[2048..];
        for (offset, value) in [
            (0, 16u32),
            (4, 33),
            (20, 1),
            (32, 32),
            (36, 32),
            (40, 16),
            (56, 0xef53),
            (76, 1),
            (84, 11),
            (88, 128),
            (92, 4),
            (96, 6),
            (1024, 3),
            (1028, 4),
            (1032, 5),
        ] {
            fs[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        fs[104..120].fill(1);
        fs[208..224].fill(2);
        let mut journal = vec![0; 8192];
        let dev = &mut journal[1024..];
        for (offset, value) in [(4, 8u32), (20, 1), (56, 0xef53), (76, 1), (96, 8)] {
            dev[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        dev[104..120].fill(2);
        let magic = 0xc03b3998u32;
        for (block, words) in [
            (2, &[magic, 4, 0, 1024, 8, 3, 1, 3][..]),
            (3, &[magic, 1, 1, 16, 8]),
            (5, &[magic, 2, 1]),
        ] {
            for (i, word) in words.iter().enumerate() {
                let at = block * 1024 + i * 4;
                journal[at..at + 4].copy_from_slice(&word.to_be_bytes());
            }
        }
        let header = &mut journal[2048..];
        header[48..64].fill(2);
        header[64..68].copy_from_slice(&1u32.to_be_bytes());
        header[256..272].fill(1);
        journal[4096..5120].fill(0xaa);
        (image, journal)
    }

    #[test]
    fn external_replay_checks_the_pair_and_cannot_reapply_an_active_log() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.img");
        let log = dir.path().join("journal.img");
        let copy = dir.path().join("copy.img");
        let (mut image, journal) = external_pair();
        fs::write(&source, &image).unwrap();
        fs::write(&log, &journal).unwrap();

        let ws = Workspace::default();
        let cancel = Cancel::default();
        ws.lock().select_image(source.clone());
        ws.inspect(512, false, cancel.clone()).unwrap();
        let replay = |input: &PathBuf, output: &PathBuf| {
            ws.replay(
                Some(0),
                true,
                |which| {
                    Ok(Some(match which {
                        Picker::ExternalJournal => input.clone(),
                        Picker::Destination => output.clone(),
                    }))
                },
                cancel.clone(),
            )
        };
        let mut foreign = journal.clone();
        foreign[2048 + 256] ^= 1;
        let wrong = dir.path().join("wrong.img");
        fs::write(&wrong, foreign).unwrap();
        assert!(replay(&wrong, &copy).is_err());
        assert!(!copy.exists());
        for existing in [&log, &source] {
            assert!(replay(&log, existing).is_err());
        }
        let saved = replay(&log, &copy).unwrap().unwrap();
        assert!(
            matches!(saved.report, JournalReport::Ext(r) if r.external_journal && (r.transactions, r.blocks) == (1, 1))
        );
        assert_eq!(saved.journal.as_ref(), Some(&log));
        assert_eq!(saved.destination, copy);
        assert_eq!(ws.lock().image.as_ref(), Some(&source));
        assert_eq!(fs::read(&source).unwrap(), image);
        image[2048 + 96] = 2;
        image[17 * 1024..18 * 1024].fill(0xaa);
        assert_eq!(fs::read(&copy).unwrap(), image);
        ws.lock().select_image(copy.clone());
        ws.inspect(512, false, cancel.clone()).unwrap();
        let again = dir.path().join("again.img");
        assert!(replay(&log, &again).is_err());
        assert!(!again.exists());
        assert_eq!(fs::read(&log).unwrap(), journal);
        assert_eq!(fs::read(&copy).unwrap(), image);
    }

    #[test]
    fn external_picker_cancellation_drops_both_choices() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.img");
        let log = dir.path().join("journal.img");
        let (image, journal) = external_pair();
        fs::write(&source, &image).unwrap();
        fs::write(&log, &journal).unwrap();
        let ws = Workspace::default();
        ws.lock().select_image(source);
        let cancel = Cancel::default();
        ws.inspect(512, false, cancel.clone()).unwrap();

        let dismiss_save = |which| {
            Ok(match which {
                Picker::ExternalJournal => Some(log.clone()),
                Picker::Destination => None,
            })
        };
        assert!(
            ws.replay(Some(0), true, dismiss_save, cancel.clone())
                .unwrap()
                .is_none()
        );
        let dismiss_log = |which| {
            assert!(matches!(which, Picker::ExternalJournal));
            Ok(None)
        };
        assert!(
            ws.replay(Some(0), true, dismiss_log, cancel.clone())
                .unwrap()
                .is_none()
        );
        let cancel_in_picker = |which| {
            assert!(matches!(which, Picker::ExternalJournal));
            cancel.cancel();
            Ok(Some(log.clone()))
        };
        assert!(
            ws.replay(Some(0), true, cancel_in_picker, cancel.clone())
                .is_err()
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
