//! TestDisk partition architecture selection (chgarch.c) and optional CHS
//! display (geometry.c, fnctdsk.c). Coordinates never change byte ranges.
use super::{
    Layout, Partition, Placement, Probe, Snapshot, View, filesystem, invalid, sector_size,
};
use crate::Cancel;
use serde::{Deserialize, Serialize};
use std::{fmt, io, path::Path};

/// Restrict inspection to one partition table or treat the input as a volume.
/// A forced choice never weakens the table's bounds or checksum checks.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, Eq, PartialEq)]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
#[serde(rename_all = "lowercase")]
pub enum Architecture {
    /// Use the normal GPT, MBR and legacy table detection order.
    #[default]
    Auto,
    /// Intel/DOS partition table, including the EBR chain.
    #[cfg_attr(feature = "cli", value(aliases = ["i386", "intel", "partition_i386"]))]
    Mbr,
    /// EFI GUID partition table, with validated backup fallback.
    #[cfg_attr(feature = "cli", value(aliases = ["efi", "partition_gpt"]))]
    Gpt,
    /// Humax word-reversed table.
    #[cfg_attr(feature = "cli", value(alias = "partition_humax"))]
    Humax,
    /// Apple Partition Map.
    #[cfg_attr(feature = "cli", value(aliases = ["mac", "partition_mac"]))]
    Apm,
    /// Probe the entire image as one volume at byte zero.
    #[cfg_attr(feature = "cli", value(aliases = ["whole", "partition_none"]))]
    None,
    /// Sun SPARC disklabel.
    #[cfg_attr(feature = "cli", value(alias = "partition_sun"))]
    Sun,
    /// Original Xbox fixed layout.
    #[cfg_attr(feature = "cli", value(alias = "partition_xbox"))]
    Xbox,
    /// Classic BSD disklabel.
    Bsd,
    /// Solaris x86 VTOC.
    #[cfg_attr(feature = "cli", value(alias = "vtoc"))]
    Solaris,
}

impl Architecture {
    /// Resolve canonical scheme names from a parsed command.
    pub fn from_name(scheme: Option<&str>) -> io::Result<Self> {
        match scheme {
            None => Ok(Self::Auto),
            Some(name) => Self::deserialize(serde::de::value::StrDeserializer::<
                serde::de::value::Error,
            >::new(name))
            .map_err(|_| invalid("unknown partition architecture")),
        }
    }

    pub(super) fn accepts(self, candidate: Self) -> bool {
        self == Self::Auto || self == candidate
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Auto => "unknown",
            Self::Mbr => "MBR",
            Self::Gpt => "GPT",
            Self::Humax => "Humax",
            Self::Apm => "APM",
            Self::None => "None",
            Self::Sun => "Sun",
            Self::Xbox => "Xbox",
            Self::Bsd => "BSD",
            Self::Solaris => "Solaris VTOC",
        }
    }
}

/// Select a PhotoRec command-line partition number, preserving empty slots
/// and the original table order. The whole-image number is 255. A missing
/// number is an error. An extended container or EBR link is a possible result.
pub fn select_partition(
    image: &Path,
    sector: u32,
    architecture: Architecture,
    number: u32,
    cancel: &Cancel,
) -> io::Result<Partition> {
    choose(image, sector, architecture, Some(number), cancel)
}

/// Use PhotoRec's initial choice from the physical list, including extended
/// partitions. With no usable table it selects the nonempty whole image.
pub fn default_partition(
    image: &Path,
    sector: u32,
    architecture: Architecture,
    cancel: &Cancel,
) -> io::Result<Partition> {
    choose(image, sector, architecture, None, cancel)
}

fn choose(
    image: &Path,
    sector: u32,
    architecture: Architecture,
    number: Option<u32>,
    cancel: &Cancel,
) -> io::Result<Partition> {
    choose_in(
        &Snapshot::open(image)?,
        sector,
        architecture,
        number,
        cancel,
    )
}

pub(crate) fn choose_in(
    snapshot: &Snapshot,
    sector: u32,
    architecture: Architecture,
    number: Option<u32>,
    cancel: &Cancel,
) -> io::Result<Partition> {
    let ss = sector_size(sector)?;
    let view = View::new(&snapshot.file, 0, snapshot.size, cancel)?;
    if cancel.cancelled() {
        return Err(io::Error::other("cancelled"));
    }
    if view.is_empty() {
        return Err(invalid("cannot select a partition in an empty image"));
    }
    let mut layout = super::tables_as(&view, sector, ss, architecture, super::TableUse::PhotoRec)?;
    // photorec.c:init_list_part adds a whole-disk row. phcli.c takes the
    // second element by default or the first match for an explicit order.
    // A link and its logical volume can have the same order.
    if architecture != Architecture::None {
        layout.partitions.push(Partition::whole(view.len()));
        layout.partitions.sort_by_key(|p| (p.offset, p.size));
    }
    let index = match number {
        Some(n) => layout
            .partitions
            .iter()
            .position(|p| p.order == Some(n))
            .ok_or_else(|| invalid(format!("partition number {n} was not found")))?,
        None => usize::from(layout.partitions.len() > 1),
    };
    layout.partitions.swap(0, index);
    layout.partitions.truncate(1);
    super::identify(&view, &mut layout)?;
    let mut p = layout.partitions.remove(0);
    if p.source == super::WHOLE_IMAGE && p.filesystem.is_none() {
        whole_backup(snapshot, cancel, &view, ss, &mut p)?;
    }
    snapshot.check()?;
    Ok(p)
}

/// A display coordinate. Sectors begin at 1, cylinders and heads at 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Chs {
    pub cylinder: u64,
    pub head: u32,
    pub sector: u32,
}

impl fmt::Display for Chs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}/{}", self.cylinder, self.head, self.sector)
    }
}

/// First and last sectors touched by the partition, both inclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ChsRange {
    pub start_lba: u64,
    pub end_lba: u64,
    pub start: Chs,
    pub end: Chs,
    /// False if either edge falls inside a logical sector.
    pub aligned: bool,
}

/// Geometry for display using the requested logical sector size.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Geometry {
    pub cylinders: u64,
    pub heads: u32,
    pub sectors_per_track: u32,
    /// Corresponds one-to-one with the partitions, in the same order.
    pub ranges: Vec<ChsRange>,
}

impl Layout {
    /// Add TestDisk-style CHS coordinates. The input size and partition
    /// extents remain authoritative, including a partial final sector.
    /// Recalculate after changing the layout or reordering partitions.
    pub fn set_geometry(&mut self, heads: u32, sectors_per_track: u32) -> io::Result<()> {
        // Sun labels can have more than 63 sectors per track.
        if !(1..=255).contains(&heads) || sectors_per_track == 0 {
            return Err(invalid(
                "expected 1..=255 heads and a positive sectors-per-track value",
            ));
        }
        let ss = sector_size(self.sector_size)?;
        let track = u64::from(sectors_per_track);
        let cylinder = track * u64::from(heads);
        let chs = |lba: u64| Chs {
            cylinder: lba / cylinder,
            head: (lba % cylinder / track) as u32,
            sector: (lba % track) as u32 + 1,
        };
        let mut ranges = Vec::with_capacity(self.partitions.len());
        for p in &self.partitions {
            let limit = p
                .offset
                .checked_add(p.size)
                .filter(|&end| p.size != 0 && end <= self.size)
                .ok_or_else(|| invalid("empty or out-of-bounds partition in layout"))?;
            let start_lba = p.offset / ss;
            let end_lba = (limit - 1) / ss;
            ranges.push(ChsRange {
                start_lba,
                end_lba,
                start: chs(start_lba),
                end: chs(end_lba),
                aligned: p.offset.is_multiple_of(ss) && limit.is_multiple_of(ss),
            });
        }
        self.geometry = Some(Geometry {
            cylinders: self.size.div_ceil(ss).div_ceil(cylinder),
            heads,
            sectors_per_track,
            ranges,
        });
        Ok(())
    }
}

// TestDisk partnone.c probes conventional backup positions before reporting
// an unknown whole disk. Use the deep scanner's evidence checks even here.
// Only metadata proving a volume at byte zero can identify this row.
pub(super) fn whole_backup(
    snapshot: &Snapshot,
    cancel: &Cancel,
    view: &View<'_>,
    ss: u64,
    p: &mut Partition,
) -> io::Result<()> {
    let mut probe = Probe::new(snapshot, cancel, ss);
    for (at, expected, count) in [
        (6 * ss, "FAT32", 1),
        (12 * ss, "exFAT", 12),
        (view.len().saturating_sub(ss), "NTFS", 1),
    ] {
        let bytes = count * ss;
        if at == 0 || at > view.len() || bytes > view.len() - at {
            continue;
        }
        let mut b = vec![0; bytes as usize];
        view.read_at(at, &mut b)?;
        if let Some((fs, length)) = filesystem(&b)
            && fs == expected
            && matches!(probe.locate(&b, at, fs, length)?, Placement::Backup(0))
        {
            p.filesystem = Some(fs.into());
            p.source
                .push_str(&format!(" + {fs} backup boot sector at byte {at}"));
            return Ok(());
        }
    }
    // Group 3 on conventional ext filesystems with one bitmap block per group.
    for bs in [1024u64, 2048, 4096] {
        let at = 3 * bs * 8 * bs + if bs == 1024 { 1024 } else { 0 };
        if at + 1024 > view.len() {
            break;
        }
        let mut sb = [0; 1024];
        view.read_at(at, &mut sb)?;
        if let Some((0, copy)) = crate::ext::backup_superblock(&sb, at, view.len()) {
            p.source.push_str(&format!(
                " + {} backup superblock at byte {at} (group {})",
                copy.filesystem, copy.group
            ));
            p.filesystem = Some(copy.filesystem);
            p.name = copy.label;
            break;
        }
    }
    Ok(())
}
