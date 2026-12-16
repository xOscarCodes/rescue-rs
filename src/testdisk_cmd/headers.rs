//! Read-only counterparts of fat1x.c, fat32.c, tntfs.c, texfat.c and thfs.c.
use super::Event;
use crate::{
    Cancel, View, boot::BootStatus, disk, filesystem::Filesystem, invalid, source::Snapshot,
};
use serde::Serialize;
use std::{fmt::Write, io};

#[derive(Debug, Serialize)]
pub struct Header {
    pub offset: u64,
    pub valid: bool,
}

#[derive(Debug, Serialize)]
pub struct HeaderReport {
    pub filesystem: &'static str,
    pub primary: Header,
    pub backup: Option<Header>,
    pub bytes_per_copy: u64,
    /// Like TestDisk, ignore FAT32's two mutable FSInfo allocation hints.
    pub identical: Option<bool>,
}

fn emit(
    offset: u64,
    bytes: &[u8],
    visit: &mut impl FnMut(Event) -> io::Result<()>,
) -> io::Result<()> {
    for (index, part) in bytes.chunks(512).enumerate() {
        let mut hex = String::with_capacity(part.len() * 2);
        for b in part {
            write!(hex, "{b:02x}").unwrap();
        }
        visit(Event::Dump {
            offset: offset + (index * 512) as u64,
            hex,
        })?;
    }
    Ok(())
}

pub(super) fn boot(
    view: &View<'_>,
    base: u64,
    sector: u32,
    status: BootStatus,
    dump: bool,
    mut visit: impl FnMut(Event) -> io::Result<()>,
) -> io::Result<HeaderReport> {
    let sector = sector as usize;
    let length = match status.filesystem {
        "FAT32" => 3 * sector,
        "exFAT" => 12 * sector,
        _ => sector,
    };
    let mut first = vec![0; length];
    view.read_at(0, &mut first)?;
    if dump {
        emit(base, &first, &mut visit)?;
    }
    let mut identical = None;
    let backup = if let Some((at, valid)) = status.backup {
        let mut other = vec![0; length];
        view.read_at(at, &mut other)?;
        identical = Some(if status.filesystem == "FAT32" {
            first[..sector + 488] == other[..sector + 488]
                && first[sector + 496..] == other[sector + 496..]
        } else {
            first == other
        });
        if dump {
            emit(base + at, &other, &mut visit)?;
        }
        Some(Header {
            offset: base + at,
            valid,
        })
    } else {
        None
    };
    Ok(HeaderReport {
        filesystem: status.filesystem,
        primary: Header {
            offset: base,
            valid: status.primary_valid,
        },
        backup,
        identical,
        bytes_per_copy: length as u64,
    })
}

pub(super) fn hfs(
    view: &View<'_>,
    base: u64,
    dump: bool,
    visit: &mut impl FnMut(Event) -> io::Result<()>,
) -> io::Result<Option<HeaderReport>> {
    if view.len() < 4096 {
        return Ok(None);
    }
    let mut front = [0; 512];
    let mut tail = [0; 512];
    let end = view.len() - 1024;
    view.read_at(1024, &mut front)?;
    view.read_at(end, &mut tail)?;
    let identify = |b: &[u8; 512]| {
        disk::hfs_header(b)
            .filter(|&(fs, len)| {
                len == view.len()
                    && (fs != "HFS"
                        || u32::from_be_bytes(b[20..24].try_into().unwrap()).is_power_of_two())
            })
            .map(|(fs, _)| fs)
    };
    let first = identify(&front);
    let last = identify(&tail);
    let Some(filesystem) = first.or(last) else {
        return Ok(None);
    };
    if first.is_some() && last.is_some() && first != last {
        return Err(invalid("conflicting HFS volume header types"));
    }
    if dump {
        emit(base + 1024, &front, visit)?;
        emit(base + end, &tail, visit)?;
    }
    Ok(Some(HeaderReport {
        filesystem,
        primary: Header {
            offset: base + 1024,
            valid: first.is_some(),
        },
        backup: Some(Header {
            offset: base + end,
            valid: last.is_some(),
        }),
        identical: Some(front == tail),
        bytes_per_copy: 512,
    }))
}

// fat32.c and tntfs.c redirect boot reads in the List submenu only when
// the backup is the single usable copy. Never substitute bytes in a raw
// partition copy or change how unrelated volume commands detect formats.
pub(super) fn for_listing(
    command: &super::Command,
    source: Snapshot,
    base: u64,
    size: u64,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<(Snapshot, Filesystem)> {
    let status = crate::boot::inspect(&source, base, size, sector, cancel)?;
    command.check_boot(status.filesystem)?;
    let reader = match status.filesystem {
        "FAT12" | "FAT16" | "FAT32" => Filesystem::Fat,
        "NTFS" => Filesystem::Ntfs,
        _ => return Err(invalid("boot,list needs a FAT or NTFS volume")),
    };
    if status.primary_valid {
        return Ok((source.within(base, size)?, reader));
    }
    crate::boot::from_backup(source, base, size, sector, cancel)
}
