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
    report: JournalReport,
}

impl Workspace {
    fn replay(
        &self,
        partition: Option<usize>,
        pick: impl FnOnce() -> Reply<Option<PathBuf>>,
        cancel: Cancel,
    ) -> Reply<Option<CopyReport>> {
        let (image, base) = {
            let s = self.lock();
            (
                s.image.clone().ok_or("Choose an image first.")?,
                s.range(partition)?.0,
            )
        };
        let Some(destination) = pick()? else {
            return Ok(None);
        };
        if destination.to_str().is_none() {
            return Err("Select a path with a valid Unicode name.".into());
        }
        let report = filesystem::replay_journal(&image, &destination, base, &cancel)
            .map_err(|e| match e.kind() {
                _ if cancel.cancelled() => "Journal replay cancelled.".into(),
                ErrorKind::AlreadyExists => "Choose a new filename. Existing files cannot be replaced.".into(),
                ErrorKind::StorageFull => "Choose a drive with space for the entire raw disk image.".into(),
                ErrorKind::InvalidData | ErrorKind::InvalidInput | ErrorKind::Unsupported => format!(
                    "{e}. Use Inspect partitions to select an ext3, ext4, HFS+ or HFSX volume with a supported internal journal."
                ),
                _ => format!("Could not replay the journal. Check the source and destination. {e}"),
            })?;
        Ok(Some(CopyReport {
            destination,
            report,
        }))
    }
}

#[tauri::command]
pub(super) async fn replay_journal(
    app: AppHandle,
    state: State<'_, Workspace>,
    partition: Option<usize>,
) -> Reply<Option<CopyReport>> {
    state
        .worker(move |ws, cancel| {
            ws.replay(
                partition,
                || {
                    app.dialog()
                        .file()
                        .set_title("Save a full raw disk copy under a new name")
                        .set_file_name("Rescue-replayed.img")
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
    fn replay_uses_inspected_offset_and_a_fresh_picker_each_time() {
        let ws = Workspace::default();
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.img");
        let copy = dir.path().join("copy.img");
        let cancel = Cancel::default();
        let pick = || Ok(Some(copy.clone()));
        fs::write(&source, disk()).unwrap();
        assert!(ws.replay(None, || panic!(), cancel.clone()).is_err());
        ws.lock().select_image(source.clone());
        ws.inspect(512, false, cancel.clone()).unwrap();
        assert!(ws.replay(Some(1), || panic!(), cancel.clone()).is_err());
        assert!(ws.replay(None, pick, cancel.clone()).is_err());
        assert!(
            ws.replay(Some(0), || Ok(None), cancel.clone())
                .unwrap()
                .is_none()
        );
        let stop = Cancel::default();
        stop.cancel();
        assert!(ws.replay(Some(0), pick, stop).is_err());
        assert!(!copy.exists());
        let saved = ws.replay(Some(0), pick, cancel.clone()).unwrap().unwrap();
        assert!(
            matches!(saved.report, JournalReport::Hfs(r) if (r.transactions, r.blocks, r.unchecked_blocks) == (1, 1, 1))
        );
        assert_eq!(saved.destination, copy);
        let bytes = fs::read(&copy).unwrap();
        assert_eq!(bytes.len(), disk().len());
        assert_eq!(&bytes[..1024], &disk()[..1024]);
        assert_eq!(&bytes[4096..4608], &[0xaa; 512]);
        assert_eq!(&bytes[18 * 512..], &[0xab; 512]);
        fs::write(&copy, b"existing").unwrap();
        assert!(ws.replay(Some(0), pick, cancel).is_err());
        assert_eq!(fs::read(&copy).unwrap(), b"existing");
        assert_eq!(ws.lock().image.as_ref(), Some(&source));
        assert_eq!(fs::read(&source).unwrap(), disk());
    }
}
