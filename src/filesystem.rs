//! Uniform, read-only access to filesystem records. Image labels must never
//! be passed directly to the host filesystem. IDs refer to the original snapshot
//! at the given volume offset.
use crate::{Cancel, View, disk, ext, fatvol, hfs, invalid, ntfs, reiser, source::Snapshot};
use serde::{Deserialize, Serialize};
use std::{io, path::Path};

mod copy;
pub(crate) use copy::copy_in;
pub use copy::{CopyOptions, CopyRecord, CopySummary, copy, copy_with_backup, verify_copy};

/// Explicit volume bounds for a surviving FAT32, exFAT or NTFS boot backup.
/// The primary must be invalid and there must be one validated backup.
#[derive(Clone, Copy, Debug)]
pub struct Backup {
    /// Exact volume byte length, including the final NTFS backup sector.
    pub length: u64,
    /// Logical sector size in bytes, one of 512, 1024, 2048 or 4096.
    pub sector: u32,
}

impl Backup {
    fn open(self, image: &Path, base: u64, cancel: &Cancel) -> io::Result<(Snapshot, Filesystem)> {
        cancel.check()?;
        crate::boot::from_backup(
            Snapshot::open(image)?,
            base,
            self.length,
            self.sector,
            cancel,
        )
    }
}

/// The metadata reader selected by the volume boot sector or superblock.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Filesystem {
    Fat,
    Exfat,
    Ntfs,
    Ext,
    Hfs,
    Reiserfs,
}

/// A reachable directory entry or a surviving record. Allocation checks
/// cannot tell if unallocated bytes were subsequently overwritten.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub filesystem: Filesystem,
    pub id: u64,
    pub path: String,
    pub size: u64,
    pub directory: bool,
    pub deleted: bool,
    pub recoverable: bool,
    /// Estimated recoverable clusters (%) for assessed deleted NTFS streams.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recoverable_percent: Option<u8>,
    /// Logical bytes that partial recovery would replace with zeros.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lost_bytes: Option<u64>,
}

/// Identify a supported filesystem at an absolute byte offset.
pub fn detect(image: &Path, base: u64, cancel: &Cancel) -> io::Result<Filesystem> {
    detect_in(&Snapshot::open(image)?, base, cancel)
}

pub(crate) fn detect_in(s: &Snapshot, base: u64, cancel: &Cancel) -> io::Result<Filesystem> {
    detect_range(s, base, s.size, cancel)
}

fn detect_range(s: &Snapshot, base: u64, end: u64, cancel: &Cancel) -> io::Result<Filesystem> {
    let len = end
        .checked_sub(base)
        .ok_or_else(|| invalid("volume is outside the image"))?;
    let v = View::new(&s.file, base, len, cancel)?;
    let mut buf = [0; 2048];
    let bytes = &mut buf[..len.min(2048) as usize];
    v.read_at(0, bytes)?;
    s.check()?;
    match disk::filesystem(bytes).map(|v| v.0) {
        _ if matches!(bytes.get(1024..1028), Some(b"H+\0\x04") | Some(b"HX\0\x05")) => {
            Ok(Filesystem::Hfs)
        }
        Some("exFAT") => Ok(Filesystem::Exfat),
        Some("FAT12" | "FAT16" | "FAT32") => Ok(Filesystem::Fat),
        Some("NTFS") => Ok(Filesystem::Ntfs),
        Some("ext2" | "ext3" | "ext4") => Ok(Filesystem::Ext),
        _ if reiser::probe(&v)? => {
            s.check()?;
            Ok(Filesystem::Reiserfs)
        }
        _ => Err(invalid(
            "no supported filesystem at the specified byte offset",
        )),
    }
}

/// Format-specific evidence from replay on a new raw image.
#[derive(Debug, Serialize)]
#[serde(tag = "filesystem", rename_all = "lowercase")]
pub enum JournalReport {
    Ext(ext::JournalReport),
    Hfs(hfs::JournalReport),
}

/// Detect the journal type on one pinned snapshot. Replay committed transactions
/// onto a new whole-image copy on separate storage. Never update the source.
pub fn replay_journal(
    image: &Path,
    dest: &Path,
    base: u64,
    cancel: &Cancel,
) -> io::Result<JournalReport> {
    replay_range(image, None, dest, base, None, cancel)
}

/// Replay on a whole-disk copy, constraining filesystem metadata and replay
/// targets to the supplied byte range. A missing length extends to image end.
pub fn replay_range(
    image: &Path,
    journal: Option<&Path>,
    dest: &Path,
    base: u64,
    length: Option<u64>,
    cancel: &Cancel,
) -> io::Result<JournalReport> {
    cancel.check()?;
    let snapshot = Snapshot::open(image)?;
    let end = match length {
        Some(n) => base
            .checked_add(n)
            .filter(|&end| end > base && end <= snapshot.size)
            .ok_or_else(|| invalid("invalid journal replay range"))?,
        None => snapshot.size,
    };
    replay(&snapshot, journal, dest, base, end, cancel)
}

/// Replay on a whole-disk copy, restricting filesystem reads and journal targets
/// to a partition from [disk::inspect_scoped]. Refuse a changed source. Supply a
/// separate raw journal device image only for an external ext3/ext4 journal.
pub fn replay_selected(
    image: &Path,
    journal: Option<&Path>,
    dest: &Path,
    scope: &disk::ScanScope,
    cancel: &Cancel,
) -> io::Result<JournalReport> {
    cancel.check()?;
    let snapshot = Snapshot::open(image)?;
    let end = scope
        .offset
        .checked_add(scope.size)
        .ok_or_else(|| invalid("partition outside image"))?;
    scope.check(&snapshot, scope.offset, end, true)?;
    replay(&snapshot, journal, dest, scope.offset, end, cancel)
}

fn replay(
    snapshot: &Snapshot,
    journal: Option<&Path>,
    dest: &Path,
    base: u64,
    end: u64,
    cancel: &Cancel,
) -> io::Result<JournalReport> {
    match detect_range(snapshot, base, end, cancel)? {
        Filesystem::Ext => {
            ext::replay_in(snapshot, journal, dest, base, end, cancel).map(JournalReport::Ext)
        }
        Filesystem::Hfs if journal.is_none() => {
            hfs::replay_in(snapshot, dest, base, end, cancel).map(JournalReport::Hfs)
        }
        _ if journal.is_some() => Err(invalid("an external journal requires ext3 or ext4")),
        _ => Err(invalid("journal replay requires ext3, ext4, HFS+ or HFSX")),
    }
}

/// Apply a matching, single-user external ext3/ext4 journal to a new raw
/// disk copy. The external journal remains unchanged. Inspect the copy
/// read-only, without attaching the original journal or mounting the volume.
pub fn replay_external_journal(
    image: &Path,
    journal: &Path,
    dest: &Path,
    base: u64,
    cancel: &Cancel,
) -> io::Result<JournalReport> {
    ext::replay_external_journal(image, journal, dest, base, cancel).map(JournalReport::Ext)
}

/// Stream records to the visitor. Use the ID, never the display path, to recover.
pub fn list(image: &Path, base: u64, cancel: &Cancel, visit: impl FnMut(Entry)) -> io::Result<()> {
    let snapshot = Snapshot::open(image)?;
    let filesystem = detect_in(&snapshot, base, cancel)?;
    list_in(&snapshot, filesystem, base, cancel, visit)
}

/// List records using a verified backup boot record in memory. The ID
/// remains relative to the original image and can be used with recover_with_backup.
pub fn list_with_backup(
    image: &Path,
    base: u64,
    backup: Backup,
    cancel: &Cancel,
    visit: impl FnMut(Entry),
) -> io::Result<()> {
    let (snapshot, reader) = backup.open(image, base, cancel)?;
    list_in(&snapshot, reader, base, cancel, visit)
}

pub(crate) fn list_in(
    snapshot: &Snapshot,
    filesystem: Filesystem,
    base: u64,
    cancel: &Cancel,
    mut visit: impl FnMut(Entry),
) -> io::Result<()> {
    macro_rules! read {
        ($reader:ident) => {
            $reader::list_in(snapshot, base, cancel, |e| {
                visit(Entry {
                    filesystem,
                    id: e.id,
                    path: e.path,
                    size: e.size,
                    directory: e.directory,
                    deleted: e.deleted,
                    recoverable: e.recoverable,
                    recoverable_percent: None,
                    lost_bytes: None,
                })
            })
        };
    }
    match filesystem {
        Filesystem::Ext => read!(ext),
        Filesystem::Hfs => read!(hfs),
        Filesystem::Reiserfs => read!(reiser),
        Filesystem::Ntfs => ntfs::list_in(snapshot, base, cancel, |e| {
            visit(Entry {
                filesystem,
                id: e.id,
                path: e.path,
                size: e.size,
                directory: e.directory,
                deleted: e.deleted,
                recoverable: e.recoverable,
                recoverable_percent: e.recoverable_percent,
                lost_bytes: e.lost_bytes,
            })
        }),
        Filesystem::Fat | Filesystem::Exfat => read!(fatvol),
    }
}

/// Re-read and verify the allocation map, then export one file to a fresh path.
/// Returns the SHA-256 digest of the saved contents.
pub fn recover(
    image: &Path,
    base: u64,
    id: u64,
    destination: &Path,
    cancel: &Cancel,
) -> io::Result<String> {
    let snapshot = Snapshot::open(image)?;
    let filesystem = detect_in(&snapshot, base, cancel)?;
    recover_in(&snapshot, filesystem, base, id, destination, cancel)
}

/// Export one record identified by list_with_backup. Revalidate the
/// surviving backup and allocation metadata before publishing a new file.
pub fn recover_with_backup(
    image: &Path,
    base: u64,
    backup: Backup,
    id: u64,
    destination: &Path,
    cancel: &Cancel,
) -> io::Result<String> {
    let (snapshot, reader) = backup.open(image, base, cancel)?;
    recover_in(&snapshot, reader, base, id, destination, cancel)
}

/// Recover the surviving bytes of a deleted NTFS stream while reading
/// through a validated backup boot record. No other filesystem is accepted.
pub fn recover_partial_with_backup(
    image: &Path,
    base: u64,
    backup: Backup,
    id: u64,
    destination: &Path,
    cancel: &Cancel,
) -> io::Result<ntfs::PartialReport> {
    let (snapshot, reader) = backup.open(image, base, cancel)?;
    if reader != Filesystem::Ntfs {
        return Err(invalid("partial undelete requires an NTFS volume"));
    }
    ntfs::recover_partial_in(&snapshot, base, id, destination, cancel)
}

fn recover_in(
    snapshot: &Snapshot,
    filesystem: Filesystem,
    base: u64,
    id: u64,
    destination: &Path,
    cancel: &Cancel,
) -> io::Result<String> {
    let reader = match filesystem {
        Filesystem::Ext => ext::recover_in,
        Filesystem::Hfs => hfs::recover_in,
        Filesystem::Reiserfs => reiser::recover_in,
        Filesystem::Ntfs => ntfs::recover_in,
        Filesystem::Fat | Filesystem::Exfat => fatvol::recover_in,
    };
    reader(snapshot, base, id, destination, cancel)
}

/// Visit unallocated runs as ascending (absolute byte offset, byte length)
/// pairs. Stops at a read or validation error, or when the visitor fails.
/// Allocation information describes the snapshot, not historical use.
pub fn free_ranges(
    image: &Path,
    base: u64,
    cancel: &Cancel,
    visit: impl FnMut(u64, u64) -> io::Result<()>,
) -> io::Result<()> {
    free_ranges_in(&Snapshot::open(image)?, base, cancel, visit)
}

// Detection, allocation metadata and carved content must use the same open
// handle even if another file is moved into the original path mid-scan.
pub(crate) fn free_ranges_in(
    snapshot: &Snapshot,
    base: u64,
    cancel: &Cancel,
    visit: impl FnMut(u64, u64) -> io::Result<()>,
) -> io::Result<()> {
    match detect_in(snapshot, base, cancel)? {
        Filesystem::Ext => ext::free_ranges_in(snapshot, base, cancel, visit),
        Filesystem::Hfs => hfs::free_ranges_in(snapshot, base, cancel, visit),
        Filesystem::Reiserfs => reiser::free_ranges_in(snapshot, base, cancel, visit),
        Filesystem::Ntfs => ntfs::free_ranges_in(snapshot, base, cancel, visit),
        Filesystem::Fat | Filesystem::Exfat => {
            fatvol::free_ranges_in(snapshot, base, cancel, visit)
        }
    }
}

// These characters can forge path components or reorder text on a terminal.
// Keep the modules' own replacement characters and stream separators.
pub(crate) fn unsafe_label_char(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '/' | '\\'
                | '\u{061c}'
                | '\u{200e}'
                | '\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
        )
}

// Refuse collisions before copying potentially large sparse files. This check
// is an optimization only. Publication must still use persist_noclobber.
pub(crate) fn stage(destination: &Path) -> io::Result<tempfile::NamedTempFile> {
    if destination.file_name().is_none() {
        return Err(invalid("invalid file destination"));
    }
    match destination.symlink_metadata() {
        Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    tempfile::NamedTempFile::new_in(parent)
}

pub(crate) fn publish(
    tmp: tempfile::NamedTempFile,
    destination: &Path,
    snapshot: &Snapshot,
    cancel: &Cancel,
) -> io::Result<()> {
    publish_checked(tmp, destination, &[snapshot], cancel)
}

/// Check all inputs after sync, immediately before publishing a staged copy.
pub(crate) fn publish_checked(
    tmp: tempfile::NamedTempFile,
    destination: &Path,
    inputs: &[&Snapshot],
    cancel: &Cancel,
) -> io::Result<()> {
    tmp.as_file().sync_all()?;
    for snapshot in inputs {
        snapshot.check()?;
    }
    if cancel.cancelled() {
        return Err(io::Error::other("cancelled"));
    }
    tmp.persist_noclobber(destination).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn publication_rechecks_cancellation_source_and_destination_after_staging() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let image = dir.path().join("image");
        let dst = dir.path().join("output");
        fs::write(&image, b"unchanged")?;
        let snapshot = Snapshot::open(&image)?;
        let cancel = Cancel::default();

        let tmp = stage(&dst)?;
        fs::write(&dst, b"new occupant")?;
        assert!(publish(tmp, &dst, &snapshot, &cancel).is_err());
        assert_eq!(fs::read(&dst)?, b"new occupant");

        let other = dir.path().join("other");
        let tmp = stage(&other)?;
        let stop = Cancel::default();
        stop.cancel();
        assert!(publish(tmp, &other, &snapshot, &stop).is_err());

        let journal = dir.path().join("journal");
        fs::write(&journal, b"old")?;
        let second = Snapshot::raw(&journal)?;
        let tmp = stage(&other)?;
        fs::write(&journal, b"changed")?;
        assert!(publish_checked(tmp, &other, &[&snapshot, &second], &cancel).is_err());

        let tmp = stage(&other)?;
        fs::write(&image, b"changed")?;
        assert!(publish(tmp, &other, &snapshot, &cancel).is_err());
        assert!(!other.exists());
        assert_eq!(fs::read_dir(dir.path())?.count(), 3);
        Ok(())
    }
}
