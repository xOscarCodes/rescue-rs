//! Uniform, read-only access to filesystem records. Never use an image-supplied
//! path as an output filename. IDs are meaningful only for the original snapshot
//! at the given volume offset.
use crate::{Cancel, View, disk, ext, fatvol, invalid, ntfs, source::Snapshot};
use serde::Serialize;
use std::{io, path::Path};

/// The metadata reader selected by the volume boot sector or superblock.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Filesystem {
    Fat,
    Exfat,
    Ntfs,
    Ext,
}

/// A reachable directory entry or a surviving record. Allocation checks
/// cannot tell if unallocated bytes were subsequently overwritten.
#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub filesystem: Filesystem,
    pub id: u64,
    pub path: String,
    pub size: u64,
    pub directory: bool,
    pub deleted: bool,
    pub recoverable: bool,
}

/// Identify a supported filesystem at an absolute byte offset.
pub fn detect(image: &Path, base: u64, cancel: &Cancel) -> io::Result<Filesystem> {
    let s = Snapshot::open(image)?;
    let len = s
        .size
        .checked_sub(base)
        .ok_or_else(|| invalid("volume is outside the image"))?;
    let v = View::new(&s.file, base, len, cancel)?;
    let mut buf = [0; 2048];
    let bytes = &mut buf[..len.min(2048) as usize];
    v.read_at(0, bytes)?;
    s.check()?;
    match disk::filesystem(bytes).map(|v| v.0) {
        Some("exFAT") => Ok(Filesystem::Exfat),
        Some("FAT12" | "FAT16" | "FAT32") => Ok(Filesystem::Fat),
        Some("NTFS") => Ok(Filesystem::Ntfs),
        Some("ext2" | "ext3" | "ext4") => Ok(Filesystem::Ext),
        _ => Err(invalid(
            "no supported filesystem at the specified byte offset",
        )),
    }
}

/// Stream records to the visitor. Use the ID, never the display path, to recover.
pub fn list(
    image: &Path,
    base: u64,
    cancel: &Cancel,
    mut visit: impl FnMut(Entry),
) -> io::Result<()> {
    let filesystem = detect(image, base, cancel)?;
    macro_rules! read {
        ($reader:ident) => {
            $reader::list(image, base, cancel, |e| {
                visit(Entry {
                    filesystem,
                    id: e.id,
                    path: e.path,
                    size: e.size,
                    directory: e.directory,
                    deleted: e.deleted,
                    recoverable: e.recoverable,
                })
            })
        };
    }
    match filesystem {
        Filesystem::Ext => read!(ext),
        Filesystem::Ntfs => read!(ntfs),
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
    let reader = match detect(image, base, cancel)? {
        Filesystem::Ext => ext::recover,
        Filesystem::Ntfs => ntfs::recover,
        Filesystem::Fat | Filesystem::Exfat => fatvol::recover,
    };
    reader(image, base, id, destination, cancel)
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
    match detect(image, base, cancel)? {
        Filesystem::Ext => ext::free_ranges(image, base, cancel, visit),
        Filesystem::Ntfs => ntfs::free_ranges(image, base, cancel, visit),
        Filesystem::Fat | Filesystem::Exfat => fatvol::free_ranges(image, base, cancel, visit),
    }
}
