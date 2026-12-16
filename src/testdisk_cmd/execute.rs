use super::{Command, Operation};
use crate::{
    Cancel,
    disk::{self, Architecture, Layout},
    filesystem::{self, CopyOptions, CopyRecord, CopySummary, Entry},
    invalid,
    source::Snapshot,
};
use std::{io, path::Path};

/// One row of a listing or a verified copy manifest.
#[derive(Debug)]
pub enum Event {
    Listed(Entry),
    Copied(CopyRecord),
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
}

impl Command {
    /// True only for scripts that require a new output file or directory.
    pub fn needs_output(&self) -> bool {
        match self.operation {
            Operation::Analyse { backup, .. } => backup,
            Operation::List { filecopy, .. } => filecopy,
            Operation::Undelete { allundelete } => allundelete,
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
        if self.needs_output() != destination.is_some() {
            return Err(invalid(
                "use a new output only for backup, filecopy or allundelete",
            ));
        }
        cancel.check()?;
        let snapshot = Snapshot::open(image)?;
        let architecture = Architecture::from_name(self.scheme.as_deref())?;
        let geom = self.geometry;
        let sector = geom.sector_size.unwrap_or(512);
        let deep = matches!(self.operation, Operation::Analyse { deep: true, .. });
        let mut layout = disk::inspect_in(&snapshot, sector, deep, architecture, cancel)?;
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
        if let Operation::Analyse { .. } = self.operation {
            let backup_sha256 = destination
                .map(|path| disk::save_backup_in(&snapshot, path, sector, architecture, cancel))
                .transpose()?;
            return Ok(Report::Layout {
                layout,
                backup_sha256,
            });
        }
        // Advanced selects a data volume, not PhotoRec's extended-container
        // or link records. A missing slot must not broaden the operation.
        let (base, size) = match self.partition {
            Some(n) => {
                let mut matching = layout.partitions.iter().filter(|p| p.order == Some(n));
                let p = matching
                    .next()
                    .ok_or_else(|| invalid("requested TestDisk slot is missing"))?;
                if matching.next().is_some() {
                    return Err(invalid("ambiguous TestDisk slot"));
                }
                (p.offset, p.size)
            }
            None => match layout.partitions.first() {
                Some(p) => (p.offset, p.size),
                None if architecture == Architecture::Auto => (0, snapshot.size),
                None => return Err(invalid("selected table has no data partitions")),
            },
        };
        let volume = snapshot.within(base, size)?;
        let reader = filesystem::detect_in(&volume, base, cancel)?;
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
