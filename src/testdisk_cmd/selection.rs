//! Temporary Advanced selections (adv.c, addpart.c and chgtype.c).
//! No table or repair operation may use the resulting layout.
use super::{Command, Geometry, Operation};
use crate::{
    Cancel, View,
    disk::{Layout, Partition},
    filesystem::Filesystem,
    invalid,
    source::Snapshot,
};
use serde::Serialize;
use std::io;

const TEMP_SLOT: u32 = 255; // common.h NO_ORDER

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Selection {
    /// A temporary range, normalized to inclusive logical sector numbers.
    Add { first: u64, last: u64, code: u8 },
    /// Change a type hint on a single existing slot.
    Type { code: u8 },
}

// On GPT chgtype.c temporarily selects arch_none. Its argument is an index
// into common.h's upart_type, never a partition GUID or an Intel type byte.
#[rustfmt::skip]
const UPART: [&str; 56] = [
    "Unknown", "APFS", "BeFS", "btrfs", "CramFS", "exFAT", "ext2", "ext3",
    "ext4", "Extended", "FAT12", "FAT16", "FAT32", "FATX", "FreeBSD", "f2fs",
    "GFS2", "HFS", "HFS+", "HFSX", "HPFS", "ISO", "JFS", "Linux SWAP",
    "Linux SWAP 2", "Linux SWAP 8K", "Linux SWAP 2 8K", "Linux SWAP 2 8K BE",
    "Linux LUKS", "Linux LVM", "Linux LVM2", "Linux md 0.9 RAID",
    "Linux md 1.x RAID", "Netware", "NTFS", "OpenBSD", "OS2 Multiboot", "ReFS",
    "ReiserFS 3.5", "ReiserFS 3.6", "ReiserFS 3.x", "ReiserFS 4", "Sun", "SysV 4",
    "UFS", "UFS 2", "UFS - Little Endian", "UFS 2 - Little Endian", "VMFS", "WBFS",
    "XFS", "XFS 2", "XFS 3", "XFS 4", "XFS 5", "ZFS",
];

fn hex(token: &str) -> io::Result<u8> {
    let digits = token
        .strip_prefix("0x")
        .or_else(|| token.strip_prefix("0X"))
        .unwrap_or(token);
    if !(1..=2).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("expected one hexadecimal type byte"));
    }
    u8::from_str_radix(digits, 16).map_err(|_| invalid("invalid partition type"))
}

fn chs(c: u64, h: u64, s: u64, heads: u64, sectors: u64) -> io::Result<u64> {
    if h >= heads || !(1..=sectors).contains(&s) {
        return Err(invalid("CHS coordinate outside geometry"));
    }
    c.checked_mul(heads)
        .and_then(|n| n.checked_add(h))
        .and_then(|n| n.checked_mul(sectors))
        .and_then(|n| n.checked_add(s - 1))
        .ok_or_else(|| invalid("CHS coordinate overflow"))
}

impl Selection {
    pub(super) fn change_type(token: &str) -> io::Result<Self> {
        Ok(Self::Type { code: hex(token)? })
    }

    pub(super) fn add(
        words: &mut &[&str],
        scheme: Option<&str>,
        geometry: Geometry,
    ) -> io::Result<Self> {
        let required = match scheme {
            Some("mbr") => "chsCHST",
            Some("sun") if geometry.heads.is_some() && geometry.sectors.is_some() => "cCT",
            Some("sun") => return Err(invalid("Sun addpart requires geometry,H and S")),
            Some("apm" | "xbox" | "gpt") => "sST",
            _ => {
                return Err(invalid(
                    "addpart requires an explicit supported partition table",
                ));
            }
        };
        // Every field must appear exactly once. Do not use upstream's
        // current-value fallback for malformed or out-of-range coordinates.
        let mut fields = [None; 7];
        for _ in 0..required.len() {
            let [key, token, rest @ ..] = *words else {
                return Err(invalid("missing addpart field or value"));
            };
            let index = required
                .find(key)
                .filter(|_| key.len() == 1)
                .ok_or_else(|| invalid("unexpected addpart field"))?;
            let number = if *key == "T" {
                u64::from(hex(token)?)
            } else {
                if !token.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(invalid("expected unsigned decimal addpart coordinate"));
                }
                token
                    .parse::<u64>()
                    .map_err(|_| invalid("invalid addpart coordinate"))?
            };
            if fields[index].replace(number).is_some() {
                return Err(invalid("duplicate addpart field"));
            }
            *words = rest;
        }
        // The fixed key set and duplicate check above guarantee all required fields.
        let f = fields.map(Option::unwrap_or_default);
        let heads = u64::from(geometry.heads.unwrap_or(255));
        let sectors = u64::from(geometry.sectors.unwrap_or(63));
        let (first, last) = match scheme {
            Some("mbr") => (
                chs(f[0], f[1], f[2], heads, sectors)?,
                chs(f[3], f[4], f[5], heads, sectors)?,
            ),
            Some("sun") => (
                chs(f[0], 0, 1, heads, sectors)?,
                chs(f[1], heads - 1, sectors, heads, sectors)?,
            ),
            _ => (f[0], f[1]),
        };
        Ok(Self::Add {
            first,
            last,
            code: f[required.len() - 1] as u8,
        })
    }

    fn code(self) -> u8 {
        match self {
            Self::Type { code } | Self::Add { code, .. } => code,
        }
    }
}

pub(super) fn slot(layout: &Layout, number: u32) -> io::Result<usize> {
    let mut matches = layout
        .partitions
        .iter()
        .enumerate()
        .filter(|(_, p)| p.order == Some(number));
    let (index, _) = matches
        .next()
        .ok_or_else(|| invalid("requested TestDisk slot is missing"))?;
    if matches.next().is_some() {
        return Err(invalid("ambiguous TestDisk slot"));
    }
    Ok(index)
}

impl Command {
    // Repeat at execution for callers constructing or modifying Commands directly.
    pub(super) fn check_selection(&self) -> io::Result<()> {
        let Some(selection) = self.selection else {
            return if self.operation == Operation::Preview {
                Err(invalid("a preview requires addpart or type"))
            } else {
                Ok(())
            };
        };
        if matches!(
            self.operation,
            Operation::Analyse { .. } | Operation::Repair { .. } | Operation::Table { .. }
        ) {
            return Err(invalid(
                "temporary selections cannot drive analysis or repairs",
            ));
        }
        let code = selection.code();
        let scheme = self.scheme.as_deref();
        let valid = match scheme {
            Some("mbr") => !matches!(code, 0 | 5 | 0x0f | 0x85 | 0xee),
            Some("apm") => !matches!(code, 0 | 6),
            Some("sun") => !matches!(code, 0 | 5),
            Some("xbox") => code != 0,
            Some("gpt" | "none") => !matches!(code, 0 | 9) && usize::from(code) < UPART.len(),
            _ => false,
        };
        if !valid {
            return Err(invalid(
                "expected a supported data type and an explicit table",
            ));
        }
        match selection {
            Selection::Type { .. } if self.partition.is_none() => {
                Err(invalid("type requires an explicit partition slot"))
            }
            Selection::Add { first, last, .. } => {
                let sector = u64::from(self.geometry.sector_size.unwrap_or(512));
                let reserved = match scheme {
                    Some("apm") => 4096,
                    Some("xbox") => 2048,
                    Some("none") => return Err(invalid("partition_none cannot add a partition")),
                    _ => sector,
                };
                if self.partition.is_some_and(|slot| slot != TEMP_SLOT)
                    || sector == 0
                    || first < reserved.div_ceil(sector)
                    || last < first
                    || last >= u64::MAX / sector
                {
                    return Err(invalid("invalid temporary range or slot (use 255)"));
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn fat_variant(&self) -> Option<&'static str> {
        match (self.scheme.as_deref(), self.selection?.code()) {
            (Some("mbr"), 1 | 0x11) | (Some("gpt" | "none"), 0x0a) => Some("FAT12"),
            (Some("mbr"), 4 | 6 | 0x0e | 0x14 | 0x16 | 0x1e) | (Some("gpt" | "none"), 0x0b) => {
                Some("FAT16")
            }
            (Some("mbr"), 0x0b | 0x0c | 0x1b | 0x1c)
            | (Some("apm"), 0x0d)
            | (Some("gpt" | "none"), 0x0c) => Some("FAT32"),
            _ => None,
        }
    }

    // A type constrains the reader family. The actual filesystem and its
    // metadata must still validate within the selected extent.
    pub(super) fn allows(&self, reader: Filesystem) -> bool {
        use Filesystem::*;
        let Some(selection) = self.selection else {
            return true;
        };
        if reader == Fat {
            return self.fat_variant().is_some();
        }
        matches!(
            (self.scheme.as_deref(), selection.code(), reader),
            (Some("mbr"), 7 | 0x17, Ntfs | Exfat)
                | (Some("mbr" | "apm" | "sun"), 0x83, Ext | Reiserfs)
                | (Some("mbr" | "apm"), 0xaf, Hfs)
                | (Some("gpt" | "none"), 5, Exfat)
                | (Some("gpt" | "none"), 6..=8, Ext)
                | (Some("gpt" | "none"), 0x11..=0x13, Hfs)
                | (Some("gpt" | "none"), 0x22, Ntfs)
                | (Some("gpt" | "none"), 0x26..=0x28, Reiserfs)
        )
    }

    // The boot menu distinguishes FAT12/16 (no backup) from FAT32.
    pub(super) fn check_boot(&self, name: &str) -> io::Result<()> {
        if self.selection.is_none() {
            return Ok(());
        }
        match name {
            "NTFS" => self.check_reader(Filesystem::Ntfs),
            "exFAT" => self.check_reader(Filesystem::Exfat),
            _ if self.fat_variant() == Some(name) => Ok(()),
            _ => Err(invalid("boot sector conflicts with the temporary type")),
        }
    }

    pub(super) fn check_reader(&self, reader: Filesystem) -> io::Result<()> {
        if !self.allows(reader) {
            return Err(invalid(
                "temporary type does not match a supported filesystem reader",
            ));
        }
        Ok(())
    }
}

impl Selection {
    pub(super) fn apply(
        self,
        command: &Command,
        image: &Snapshot,
        layout: &mut Layout,
        cancel: &Cancel,
    ) -> io::Result<()> {
        let scheme = command.scheme.as_deref();
        let code = self.code();
        let hint = matches!(scheme, Some("gpt" | "none"));
        let index = match self {
            Self::Type { .. } => {
                let number = command.partition.ok_or_else(|| invalid("missing slot"))?;
                let index = slot(layout, number)?;
                // Forced APM and Xbox inspection may carry an explanatory
                // warning even when every original slot is unambiguous.
                if matches!(scheme, Some("mbr" | "gpt")) {
                    crate::disk::check_repair_table(layout)
                        .map_err(|_| invalid("ambiguous table for a temporary type"))?;
                }
                let row = &mut layout.partitions[index];
                row.source.push_str(" + temporary type");
                if !hint {
                    row.source.push_str(&format!(" (was {})", row.kind));
                }
                index
            }
            Self::Add { first, last, .. } => {
                let (table, extension) = match scheme {
                    Some("mbr") => ("MBR", true),
                    Some("gpt") => ("GPT", true),
                    Some("sun") => ("Sun", true),
                    Some("apm") => ("APM", false),
                    Some("xbox") => ("Xbox", false),
                    _ => return Err(invalid("unsupported addpart table")),
                };
                // Additions start with automatic inspection, so a conflicting
                // table cannot be hidden by forcing a different architecture.
                // The standard Xbox layout always carries one advisory.
                if layout.warnings.len() > usize::from(layout.scheme == "Xbox")
                    || (layout.scheme != "unknown" && layout.scheme != table)
                {
                    return Err(invalid("conflicting or damaged partition table"));
                }
                let ss = u64::from(layout.sector_size);
                if last >= layout.size / ss {
                    return Err(invalid("temporary partition exceeds image"));
                }
                let offset = first * ss;
                let end = (last + 1) * ss;
                if layout.partitions.iter().any(|p| {
                    p.order == Some(TEMP_SLOT) || (p.offset < end && offset < p.offset + p.size)
                }) {
                    return Err(invalid(
                        "temporary partition overlaps an entry or slot 255 is occupied",
                    ));
                }
                let index = layout.partitions.partition_point(|p| p.offset < offset);
                // adv.c resets the cursor to the first row after addpart.
                // Never silently export an older partition instead.
                if index != 0
                    && command.partition.is_none()
                    && command.operation != Operation::Preview
                {
                    return Err(invalid("select the added partition explicitly with 255"));
                }
                let view = View::new(&image.file, 0, image.size, cancel)?;
                check_metadata(&view, layout, first, last)?;
                if layout.scheme == "unknown" {
                    layout
                        .warnings
                        .push(format!("No validated {table} table found."));
                    layout.scheme = table.into();
                }
                let source = if extension {
                    "temporary addpart (Rust extension)"
                } else {
                    "temporary addpart"
                };
                layout.partitions.insert(
                    index,
                    Partition {
                        order: Some(TEMP_SLOT),
                        offset,
                        size: end - offset,
                        kind: "no GUID".into(),
                        name: String::new(),
                        filesystem: None,
                        source: source.into(),
                    },
                );
                layout
                    .warnings
                    .push("Slot 255 is temporary. No partition table was written.".into());
                index
            }
        };
        let row = &mut layout.partitions[index];
        if hint {
            row.filesystem = Some(UPART[usize::from(code)].into());
            row.source
                .push_str(&format!(" (filesystem hint 0x{code:02x})"));
        } else {
            row.kind = format!("0x{code:02x}");
        }
        cancel.check()?;
        image.check()
    }
}

// Normal Advanced inspection hides extended containers, and a gap in the
// visible rows may still include table sectors. Use the same open snapshot.
fn check_metadata(view: &View<'_>, layout: &Layout, first: u64, last: u64) -> io::Result<()> {
    let ss = u64::from(layout.sector_size);
    match layout.scheme.as_str() {
        "GPT" => {
            // Both headers and arrays were validated without warnings.
            // A hybrid MBR could contain additional, competing ranges.
            super::table::check_protective_mbr(view, ss)?;
            let mut usable = [0; 16];
            view.read_at(ss + 40, &mut usable)?;
            let start = u64::from_le_bytes(usable[..8].try_into().unwrap());
            let end = u64::from_le_bytes(usable[8..].try_into().unwrap());
            if first < start || last > end {
                return Err(invalid("temporary range outside GPT usable sectors"));
            }
        }
        "unknown" => crate::disk::reject_other_formats(view, ss, false)?,
        "MBR" => {
            crate::disk::reject_other_formats(view, ss, false)?;
            let mut entries = [0; 64];
            view.read_at(446, &mut entries)?;
            for e in entries.as_chunks::<16>().0 {
                if matches!(e[4], 5 | 0x0f | 0x85) {
                    let start = u64::from(u32::from_le_bytes(e[8..12].try_into().unwrap()));
                    let count = u64::from(u32::from_le_bytes(e[12..16].try_into().unwrap()));
                    if first < start + count && start <= last {
                        return Err(invalid("temporary range overlaps an extended partition"));
                    }
                }
            }
        }
        "APM" => {
            let mut unit = [0; 2];
            view.read_at(2, &mut unit)?;
            let map_end =
                u64::from(u16::from_be_bytes(unit)) * (layout.partitions.len() as u64 + 1);
            if first * ss < map_end {
                return Err(invalid("temporary range overlaps the partition map"));
            }
        }
        _ => (),
    }
    Ok(())
}
