//! Compact export of the unused search space, as in PhotoRec's gen_image.
//! The manifest gives exact byte ranges, including noncontiguous file runs.
use crate::{
    Cancel, Fragment, Stats, View, filesystem, invalid, output::verify_entries, resume::Header,
    source::Snapshot,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    io::{self, Write},
    ops::Range,
    path::Path,
};

// Up to 16 MiB of pairs, independent of image size. Sorting and merging
// happen in place. Never allocate space based on unverified summary counts.
const MAX_EXTENTS: usize = 1 << 20;

#[derive(Debug, Serialize)]
pub struct RemainingReport {
    /// Absolute offset of the original search window.
    pub range_offset: u64,
    /// Search window size, including any allocated areas excluded from carving.
    pub total: u64,
    pub skipped_allocated: u64,
    /// Number of verified manifest entries.
    pub files: u64,
    /// Size of the union of all recovered physical extents.
    pub carved_bytes: u64,
    /// Number of disjoint source ranges concatenated in the export.
    pub runs: u64,
    /// Length and SHA-256 of the compacted output.
    pub bytes: u64,
    pub sha256: String,
}

fn stream(
    image: &View<'_>,
    cancel: &Cancel,
    buf: &mut [u8],
    mut range: Range<u64>,
    mut consume: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
    while range.start < range.end {
        cancel.check()?;
        let n = (range.end - range.start).min(buf.len() as u64) as usize;
        image.read_at(range.start, &mut buf[..n])?;
        consume(&buf[..n])?;
        range.start += n as u64;
    }
    Ok(())
}

fn coverage(
    view: &View<'_>,
    dir: &Path,
    cancel: &Cancel,
    buffer: &mut [u8],
) -> io::Result<(Stats, Vec<Range<u64>>)> {
    let mut extents = Vec::new();
    let (check, stats) = verify_entries(dir, cancel, |entry| {
        let single = Fragment {
            offset: entry.offset,
            size: entry.size,
        };
        let runs = if entry.fragments.is_empty() {
            std::slice::from_ref(&single)
        } else {
            &entry.fragments
        };
        if runs.len() > MAX_EXTENTS - extents.len() {
            return Err(invalid("too many source extents for remaining export"));
        }
        // Hash in logical file order before rearranging into physical order.
        let mut hash = Sha256::new();
        for run in runs {
            // verify_entries has checked each end for overflow.
            let range = run.offset..run.offset + run.size;
            if range.end > view.len() {
                return Err(invalid("recovered extent outside the supplied image"));
            }
            stream(view, cancel, buffer, range.clone(), |bytes| {
                hash.update(bytes);
                Ok(())
            })?;
            extents.push(range);
        }
        let digest = format!("{:x}", hash.finalize());
        if entry.sha256.as_deref() != Some(&digest) {
            return Err(invalid("recovered bytes differ from the supplied image"));
        }
        Ok(())
    })?;
    let stats = stats
        .filter(|_| check.ok())
        .ok_or_else(|| invalid("expected a completed and verified carving run"))?;
    cancel.check()?;
    extents.sort_unstable_by_key(|r| r.start);
    extents.dedup_by(|later, earlier| {
        if later.start > earlier.end {
            return false;
        }
        earlier.end = earlier.end.max(later.end);
        true
    });
    Ok((stats, extents))
}

/// Concatenate uncarved bytes in ascending source order into a new file.
/// Validate the completed recovery, its source extents and the allocation map
/// (when applicable) against the same open image. See docs/remaining.md.
pub fn remaining(
    image: &Path,
    dir: &Path,
    output: &Path,
    cancel: &Cancel,
) -> io::Result<RemainingReport> {
    cancel.check()?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if parent.canonicalize()?.starts_with(dir.canonicalize()?) {
        return Err(invalid(
            "create the remaining image outside the recovery directory",
        ));
    }
    let mut tmp = filesystem::stage(output)?;
    let source = Snapshot::open(image)?;
    let view = View::new(&source.file, 0, source.size, cancel)?;
    let mut buffer = vec![0; 128 * 1024];
    let (stats, extents) = coverage(&view, dir, cancel, &mut buffer)?;
    Header::check_source(dir, &source, &stats)?;
    if stats.skipped_unselected != 0 {
        return Err(invalid(
            "cannot reconstruct excluded group boundaries from the summary",
        ));
    }
    let end = stats
        .range_offset
        .checked_add(stats.total)
        .filter(|&n| n <= source.size)
        .ok_or_else(|| invalid("search window outside the supplied image"))?;
    let mut carved = extents.into_iter().peekable();
    let mut digest = Sha256::new();
    let mut bytes = 0;
    let mut runs = 0;
    let mut last_end = None;
    let mut emit = |start: u64, stop: u64| -> io::Result<()> {
        if start < stop {
            stream(&view, cancel, &mut buffer, start..stop, |data| {
                tmp.write_all(data)?;
                digest.update(data);
                Ok(())
            })?;
            runs += u64::from(last_end != Some(start));
            last_end = Some(stop);
            bytes += stop - start;
        }
        Ok(())
    };

    // Both inputs are now in physical order. Consume a carved extent only
    // within the selected search space. A range crossing allocated bytes
    // cannot have been produced by the corresponding free-space scan.
    let mut selected = 0;
    let mut cursor = stats.range_offset;
    let mut export = |mut start: u64, size: u64| -> io::Result<()> {
        cancel.check()?;
        if start >= end {
            return Ok(());
        }
        if start < cursor {
            return Err(invalid("overlapping search ranges"));
        }
        let stop = start + size.min(end - start);
        cursor = stop;
        selected += stop - start;
        while let Some(next) = carved.peek_mut() {
            cancel.check()?;
            if next.start >= stop {
                break;
            }
            if next.start < start {
                return Err(invalid("recovered extent outside the search space"));
            }
            emit(start, next.start)?;
            if next.end > stop {
                next.start = stop;
                return Ok(());
            }
            start = next.end;
            carved.next();
        }
        emit(start, stop)
    };
    if stats.skipped_allocated > 0 {
        filesystem::free_ranges_in(&source, stats.range_offset, cancel, export)?;
    } else {
        export(stats.range_offset, stats.total)?;
    }
    if carved.next().is_some() || selected != stats.total - stats.skipped_allocated {
        return Err(invalid("search space differs from the recorded recovery"));
    }
    cancel.check()?;
    filesystem::publish(tmp, output, &source, cancel)?;
    Ok(RemainingReport {
        range_offset: stats.range_offset,
        total: stats.total,
        skipped_allocated: stats.skipped_allocated,
        files: stats.files,
        carved_bytes: selected - bytes,
        runs,
        bytes,
        sha256: format!("{:x}", digest.finalize()),
    })
}
