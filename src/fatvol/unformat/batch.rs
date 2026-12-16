//! Plan all estimates before creating output. Reuse the carving manifest,
//! cancellation and verification conventions without running a header scan.
use super::{Area, Entry, MAX_RUNS, Snapshot, volume};
use crate::{
    Cancel, Event, Extent, Fragment, Integrity, Options, Stats, View, invalid, output::Output,
};
use std::{
    io,
    ops::Range,
    path::Path,
    time::{Duration, Instant},
};

impl Area {
    // Session rows use absolute bytes. Only volume metadata may be read
    // outside their union. Keep both directory and file estimates wholly
    // within the intersection with the current allocation map.
    fn restrict(
        &mut self,
        allowed: &[Fragment],
        base: u64,
        len: u64,
        sector: u64,
        cancel: &Cancel,
    ) -> io::Result<u64> {
        if allowed.is_empty() {
            return Err(invalid("empty FAT unformat selection"));
        }
        let mut runs: Vec<Range<u64>> = Vec::new();
        let mut previous = 0;
        let mut skipped = len;
        for row in allowed {
            cancel.check()?;
            let start = row.offset.checked_sub(base);
            let end = start.and_then(|n| n.checked_add(row.size));
            let (Some(start), Some(end)) = (start, end) else {
                return Err(invalid("FAT unformat selection outside volume"));
            };
            if start < previous
                || start == end
                || end > len
                || !start.is_multiple_of(sector)
                || !end.is_multiple_of(sector)
            {
                return Err(invalid("invalid FAT unformat selection"));
            }
            previous = end;
            skipped -= row.size;
            let first = self.0.partition_point(|r| r.end <= start);
            for free in self.0[first..].iter().take_while(|r| r.start < end) {
                cancel.check()?;
                let range = free.start.max(start)..free.end.min(end);
                // A saved header can divide one contiguous free extent.
                if let Some(last) = runs.last_mut().filter(|last| last.end == range.start) {
                    last.end = range.end;
                } else {
                    if runs.len() >= MAX_RUNS {
                        return Err(invalid("too many selected runs for FAT unformat"));
                    }
                    runs.push(range);
                }
            }
        }
        self.0 = runs;
        Ok(skipped)
    }
}

fn check_quotas(files: &[Entry], opts: &Options, cancel: &Cancel) -> io::Result<()> {
    if files.len() as u64 > opts.max_files {
        return Err(invalid("max_files exceeded"));
    }
    let mut remaining = opts.max_output_bytes;
    for file in files {
        cancel.check()?;
        if file.size > opts.max_file_size {
            return Err(invalid("max_file_size exceeded"));
        }
        remaining = remaining
            .checked_sub(file.size)
            .ok_or_else(|| invalid("max_output_bytes exceeded"))?;
    }
    Ok(())
}

struct Progress<F> {
    event: F,
    stats: Stats,
    start: Instant,
    last: Instant,
}

impl<F: FnMut(Event)> Progress<F> {
    fn report(&mut self, in_flight: u64, force: bool) {
        if force || self.last.elapsed() >= Duration::from_millis(200) {
            self.last = Instant::now();
            self.stats.elapsed_ms = self.start.elapsed().as_millis() as u64;
            let mut status = self.stats.clone();
            status.in_flight_bytes = in_flight;
            (self.event)(Event::Progress(status));
        }
    }
}

pub(crate) fn run_in(
    snapshot: Snapshot,
    output: Option<&Path>,
    opts: &Options,
    sector: u32,
    allowed: Option<&[Fragment]>,
    cancel: &Cancel,
    event: impl FnMut(Event),
) -> io::Result<Stats> {
    let start = Instant::now();
    let base = opts.offset;
    let total = opts
        .length
        .ok_or_else(|| invalid("FAT unformat requires an exact volume length"))?;
    if opts.ext_selection.is_some() || opts.fragment_pass || opts.mode_ext2 {
        return Err(invalid("incompatible search pass for FAT unformat"));
    }
    if opts.max_file_size == 0 {
        return Err(invalid("max_file_size must be positive"));
    }
    if let Some(scope) = &opts.scope {
        if scope.offset != base || scope.size != total {
            return Err(invalid("FAT unformat requires the entire selected volume"));
        }
        let end = base
            .checked_add(total)
            .ok_or_else(|| invalid("FAT volume range overflow"))?;
        scope.check(&snapshot, base, end, true)?;
    }
    let sector = u64::from(sector);
    let snapshot = snapshot.within(base, total)?;
    let v = volume(&snapshot, base, total, sector, cancel)?;
    // A visitor can change the working directory between findings.
    let output = output.map(std::path::absolute).transpose()?;
    let mut progress = Progress {
        event,
        stats: Stats {
            range_offset: base,
            total,
            ..Stats::default()
        },
        start,
        last: start,
    };
    let mut destination = None;
    progress.report(0, true);
    let result = (|| -> io::Result<()> {
        cancel.check()?;
        let mut area = Area::new(&v, sector, opts.unallocated)?;
        if let Some(runs) = allowed {
            progress.stats.skipped_unselected = area.restrict(runs, base, total, sector, cancel)?;
        }
        let included: u64 = area.0.iter().map(|r| r.end - r.start).sum();
        progress.stats.skipped_allocated = total - progress.stats.skipped_unselected - included;
        let files = area.files(&v, base, sector, |at| {
            progress.stats.scanned = at;
            progress.report(0, false);
        })?;
        progress.stats.scanned = total;
        check_quotas(&files, opts, cancel)?;
        cancel.check()?;
        snapshot.check()?;
        let out = destination.insert(Output::new(output.as_deref(), opts)?);
        for file in files {
            cancel.check()?;
            snapshot.check()?;
            let data = View::new(&snapshot.file, file.offset, file.size, cancel)?;
            let extent = Extent {
                size: file.size,
                // A stale label is neither a trusted path nor proof of type.
                extension: "bin".into(),
                integrity: Integrity::Estimated,
            };
            let finding =
                out.publish(&data, file.offset, &extent, |n| progress.report(n, false))?;
            snapshot.check()?;
            progress.stats.candidates += 1;
            progress.stats.files += 1;
            progress.stats.bytes += file.size;
            (progress.event)(Event::Found(finding));
        }
        Ok(())
    })();
    if let Err(e) = result
        && !(cancel.cancelled()
            && matches!(e.kind(), io::ErrorKind::Other | io::ErrorKind::Interrupted)
            && e.to_string() == "cancelled")
    {
        return Err(e);
    }
    snapshot.check()?;
    progress.stats.cancelled = cancel.cancelled();
    progress.stats.elapsed_ms = start.elapsed().as_millis() as u64;
    if let Some(mut out) = destination {
        out.finish(&progress.stats)?;
    }
    (progress.event)(Event::Progress(progress.stats.clone()));
    Ok(progress.stats)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_free_runs_to_absolute_session_rows_without_bridging_gaps() -> io::Result<()> {
        let sector = 512;
        let base = 4096;
        let len = 20 * sector;
        let cancel = Cancel::default();
        let row = |start: u64, count: u64| Fragment {
            offset: base + start * sector,
            size: count * sector,
        };
        let mut area = Area(vec![sector..10 * sector, 11 * sector..len]);
        let rows = [row(0, 4), row(4, 3), row(9, 4)];
        let excluded = area.restrict(&rows, base, len, sector, &cancel)?;
        assert_eq!(excluded, 9 * sector);
        assert_eq!(
            area.0,
            [
                sector..7 * sector,
                9 * sector..10 * sector,
                11 * sector..13 * sector
            ]
        );
        assert!(area.contains(3 * sector, 6 * sector));
        assert!(!area.contains(6 * sector, 10 * sector));
        assert!(!area.contains(9 * sector, 12 * sector));
        Ok(())
    }

    #[test]
    fn reject_empty_unaligned_overlapping_or_out_of_volume_rows() {
        let row = |offset, size| Fragment { offset, size };
        for rows in [
            vec![],
            vec![row(0, 512)],
            vec![row(512, 513)],
            vec![row(513, 512)],
            vec![row(512, 0)],
            vec![row(1024, u64::MAX)],
            vec![row(2048, 512)],
            vec![row(512, 1024), row(1024, 512)],
        ] {
            assert!(
                Area(vec![])
                    .restrict(&rows, 512, 1536, 512, &Cancel::default())
                    .is_err()
            );
        }
    }
}
