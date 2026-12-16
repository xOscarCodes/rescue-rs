use super::{
    Command, HeaderReport, ImageReport, Operation, RepairReport, Selection, SuperblockHit,
    TableChange, TableReport, headers, image, selection, superblock,
};
use crate::{
    Cancel, View,
    disk::{self, Architecture, Layout},
    filesystem::{self, CopyOptions, CopyRecord, CopySummary, Entry, Filesystem},
    invalid,
    source::Snapshot,
};
use std::{io, path::Path};

/// One output record, header dump fragment or partition image progress update.
#[derive(Debug)]
pub enum Event {
    Listed(Entry),
    Copied(CopyRecord),
    Progress { bytes: u64, total: u64 },
    Superblock(SuperblockHit),
    Dump { offset: u64, hex: String },
}

/// Completion information. The partition log digest is present only for
/// an explicit `analyse,backup` to a fresh destination.
#[derive(Debug)]
pub enum Report {
    Layout {
        layout: Layout,
        backup_sha256: Option<String>,
    },
    Listed {
        entries: u64,
    },
    Copied(CopySummary),
    Imaged(ImageReport),
    Repaired(RepairReport),
    Table(TableReport),
    Superblocks {
        found: u64,
    },
    Headers(HeaderReport),
}

impl Command {
    /// True only for scripts that require a new output file or directory.
    pub fn needs_output(&self) -> bool {
        match self.operation {
            Operation::Analyse { backup, .. } => backup,
            Operation::List { filecopy, .. } | Operation::BootList { filecopy, .. } => filecopy,
            Operation::Undelete { allundelete } => allundelete,
            Operation::Copy | Operation::Repair { .. } | Operation::Table { .. } => true,
            Operation::Preview | Operation::Boot { .. } | Operation::Superblock { .. } => false,
        }
    }

    /// Run an analysis, directory listing or export on a single open image.
    /// The command stream cannot supply a host path. A destination is required
    /// for copy operations and forbidden for read-only operations. A filecopy
    /// always exports a tree, including for a non-recursive listing script.
    pub fn execute(
        &self,
        image: &Path,
        destination: Option<&Path>,
        max_files: u64,
        max_bytes: u64,
        cancel: &Cancel,
        mut visit: impl FnMut(Event) -> io::Result<()>,
    ) -> io::Result<Report> {
        self.check_selection()?;
        if self.needs_output() != destination.is_some() {
            return Err(invalid(
                "use a new output only for backup, copy, repair, table changes, filecopy or allundelete",
            ));
        }
        if max_files == 0
            && matches!(
                self.operation,
                Operation::Copy
                    | Operation::Repair { .. }
                    | Operation::Table { .. }
                    | Operation::Analyse { backup: true, .. }
            )
        {
            return Err(invalid("file limit does not allow a new output file"));
        }
        cancel.check()?;
        let snapshot = Snapshot::open(image)?;
        let architecture = Architecture::from_name(self.scheme.as_deref())?;
        let geom = self.geometry;
        let sector = geom.sector_size.unwrap_or(512);
        if let Operation::Table { change } = self.operation {
            // Also validate directly constructed library commands.
            change.check(self.scheme.as_deref(), geom)?;
            if self.partition.is_some() {
                return Err(invalid("a table operation cannot select a partition"));
            }
            if snapshot.size > max_bytes {
                return Err(invalid("whole-image copy exceeds output byte limit"));
            }
        }
        let mut layout = match self.operation {
            // Check competing tables even when a particular output was requested.
            Operation::Table {
                change: TableChange::Write,
            } => disk::inspect_in(&snapshot, sector, true, Architecture::Auto, cancel)?,
            Operation::Analyse { deep, .. } => {
                disk::inspect_in(&snapshot, sector, deep, architecture, cancel)?
            }
            _ if matches!(self.selection, Some(Selection::Add { .. })) => {
                disk::advanced_layout_in(&snapshot, sector, Architecture::Auto, cancel)?
            }
            _ => disk::advanced_layout_in(&snapshot, sector, architecture, cancel)?,
        };
        if let Some(selection) = self.selection {
            selection.apply(self, &snapshot, &mut layout, cancel)?;
        }
        if geom.heads.is_some() || geom.sectors.is_some() || geom.cylinders.is_some() {
            layout.set_geometry(geom.heads.unwrap_or(255), geom.sectors.unwrap_or(63))?;
            if let Some(requested) = geom.cylinders
                && layout.geometry.as_ref().map(|g| g.cylinders) != Some(u64::from(requested))
            {
                return Err(invalid(
                    "cylinder count must match the rounded image capacity",
                ));
            }
        }
        if let Operation::Table { change } = self.operation {
            let path = destination.ok_or_else(|| invalid("missing output file"))?;
            return change
                .apply(&snapshot, path, architecture, &layout, cancel)
                .map(Report::Table);
        }
        if matches!(
            self.operation,
            Operation::Analyse { .. } | Operation::Preview
        ) {
            let backup_sha256 = destination
                .map(|path| {
                    disk::save_backup_in(&snapshot, path, sector, architecture, max_bytes, cancel)
                })
                .transpose()?;
            return Ok(Report::Layout {
                layout,
                backup_sha256,
            });
        }
        // Advanced selects a data volume, not PhotoRec's extended-container
        // or link records. A missing slot must not broaden the operation.
        let (base, size, kind) = match self.partition {
            Some(n) => {
                let p = &layout.partitions[selection::slot(&layout, n)?];
                (p.offset, p.size, p.kind.as_str())
            }
            None => match layout.partitions.first() {
                Some(p) => (p.offset, p.size, p.kind.as_str()),
                None if architecture == Architecture::Auto => (0, snapshot.size, ""),
                None => return Err(invalid("selected table has no data partitions")),
            },
        };
        if let Operation::Repair { repair } = self.operation {
            disk::check_repair_table(&layout)?;
            // Repairs validate one bounded volume, then publish a new image
            // containing every byte outside that volume unchanged.
            let path = destination.ok_or_else(|| invalid("missing output file"))?;
            if snapshot.size > max_bytes {
                return Err(invalid("whole-image repair exceeds output byte limit"));
            }
            let end = base
                .checked_add(size)
                .filter(|&end| end <= snapshot.size && size != 0)
                .ok_or_else(|| invalid("repair volume outside image"))?;
            let mbr = (layout.scheme == "MBR" && layout.warnings.is_empty()).then_some(kind);
            return repair
                .apply(&snapshot, path, base..end, sector, mbr, cancel)
                .map(Report::Repaired);
        }
        let (volume, boot_reader) = if matches!(self.operation, Operation::BootList { .. }) {
            let (volume, reader) =
                headers::for_listing(self, snapshot, base, size, sector, cancel)?;
            (volume, Some(reader))
        } else {
            (snapshot.within(base, size)?, None)
        };
        let view = View::new(&volume.file, base, size, cancel)?;
        let mut header_event = |event| {
            cancel.check()?;
            visit(event)
        };
        match self.operation {
            Operation::Copy => {
                let path = destination.ok_or_else(|| invalid("missing output file"))?;
                if size > max_bytes {
                    return Err(invalid("partition image exceeds output byte limit"));
                }
                return image::copy(&volume, &view, base, path, cancel, visit).map(Report::Imaged);
            }
            Operation::Boot { dump } => {
                let status = crate::boot::inspect(&volume, base, size, sector, cancel)?;
                self.check_boot(status.filesystem)?;
                let report = headers::boot(&view, base, sector, status, dump, header_event)?;
                cancel.check()?;
                volume.check()?;
                return Ok(Report::Headers(report));
            }
            Operation::Superblock { dump } => {
                let report = if self.allows(Filesystem::Hfs)
                    && let Some(report) = headers::hfs(&view, base, dump, &mut header_event)?
                {
                    Report::Headers(report)
                } else {
                    self.check_reader(Filesystem::Ext)?;
                    if dump {
                        return Err(invalid("superblock,dump needs a recognizable HFS header"));
                    }
                    let found = superblock::search(&view, base, visit)?;
                    Report::Superblocks { found }
                };
                cancel.check()?;
                volume.check()?;
                return Ok(report);
            }
            _ => (),
        }
        let reader = match boot_reader {
            Some(reader) => reader,
            None => filesystem::detect_in(&volume, base, cancel)?,
        };
        self.check_reader(reader)?;
        let undelete = matches!(self.operation, Operation::Undelete { .. });
        if let Some(path) = destination {
            let options = CopyOptions {
                deleted_only: undelete,
                max_files,
                max_bytes,
                ..Default::default()
            };
            let mut callback = Ok(());
            let summary = filesystem::copy_in(volume, reader, base, path, &options, cancel, |r| {
                if callback.is_ok() {
                    callback = visit(Event::Copied(r));
                    if callback.is_err() {
                        cancel.cancel();
                    }
                }
            });
            callback?;
            return Ok(Report::Copied(summary?));
        }
        let recursive = undelete
            || matches!(
                self.operation,
                Operation::List {
                    recursive: true,
                    ..
                } | Operation::BootList {
                    recursive: true,
                    ..
                }
            );
        let mut count = 0;
        let mut result = Ok(());
        let listed = filesystem::list_in(&volume, reader, base, cancel, |entry| {
            if result.is_err()
                || undelete && !entry.deleted
                || !recursive && entry.path.trim_start_matches('/').contains('/')
            {
                return;
            }
            count += 1;
            result = visit(Event::Listed(entry));
            if result.is_err() {
                cancel.cancel();
            }
        });
        result?;
        listed?;
        cancel.check()?;
        volume.check()?;
        Ok(Report::Listed { entries: count })
    }
}
