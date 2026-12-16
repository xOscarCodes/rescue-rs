//! Derive readable names and optional timestamps on fresh copies only.
use super::*;
use std::{
    io::{BufWriter, Seek},
    time::{Duration, UNIX_EPOCH},
};

#[derive(Default, Debug, Serialize)]
pub struct Organization {
    pub files: u64,
    pub renamed: u64,
    pub times_set: u64,
    pub times_unavailable: u64,
}

fn valid_prefix(value: &str) -> bool {
    (1..=96).contains(&value.len())
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

// A display title is never an input path. Only accept a bounded, single
// component followed by the original canonical, offset-derived filename.
pub(super) fn check_name(actual: &str, canonical: &str) -> bool {
    actual
        .strip_suffix(canonical)
        .and_then(|s| s.strip_suffix("__"))
        .is_some_and(valid_prefix)
}

fn prefix(meta: &metadata::Metadata) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(date) = &meta.date {
        let digits: String = date.chars().filter(char::is_ascii_digit).take(14).collect();
        if digits.len() == 14 {
            parts.push(digits)
        }
    }
    if let Some(label) = &meta.suggested_name
        && valid_prefix(label)
    {
        parts.push(label.clone())
    }
    let value = parts.join("_");
    valid_prefix(&value).then_some(value)
}

/// Build an independent named copy of a verified carving run. The old run
/// remains verifiable. Only explicit UTC instants can set host modification
/// times, and only on request. Stored file bytes and digests do not change.
pub fn organize(
    dir: &Path,
    destination: &Path,
    restore_times: bool,
    cancel: &Cancel,
    mut visit: impl FnMut(&Finding, &metadata::Metadata, bool) -> io::Result<()>,
) -> io::Result<Organization> {
    cancel.check()?;
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if parent.canonicalize()?.starts_with(dir.canonicalize()?) || destination.try_exists()? {
        return Err(invalid("choose a new folder outside the original run"));
    }
    // Stage the exact checked rows in a private temporary file so a late
    // error cannot publish unauthenticated names or a partial result tree.
    let mut spool = tempfile::tempfile_in(parent)?;
    let mut rows = BufWriter::new(&mut spool);
    let (check, stats) = verify_entries(dir, cancel, |entry| {
        serde_json::to_writer(&mut rows, entry)?;
        rows.write_all(b"\n")
    })?;
    let mut stats = stats
        .filter(|s| check.ok() && !s.organized)
        .ok_or_else(|| invalid("expected an original, completed and verified carving run"))?;
    rows.flush()?;
    drop(rows);
    spool.rewind()?;
    cancel.check()?;
    let mut out = Output::new(Some(destination), &Options::default())?;
    let manifest = &mut out.dest.as_mut().unwrap().1;
    let mut report = Organization::default();
    for row in BufReader::new(spool).split(b'\n') {
        cancel.check()?;
        let mut entry: Finding = serde_json::from_slice(&row?)?;
        let original = entry
            .filename
            .as_ref()
            .ok_or_else(|| invalid("missing filename"))?;
        let mut tmp = tempfile::NamedTempFile::new_in(destination)?;
        let (digest, n) = copy_reporting(
            regular(&dir.join(original))?.take(entry.size),
            &mut tmp,
            |_| {},
            Some(cancel),
        )?;
        if n != entry.size || entry.sha256.as_deref() != Some(&digest) {
            return Err(invalid("file changed after verification"));
        }
        let meta = metadata::read(tmp.path(), cancel)?;
        let target = match prefix(&meta) {
            Some(p) => {
                report.renamed += 1;
                format!("{p}__{original}")
            }
            None => original.clone(),
        };
        let mut restored = false;
        if restore_times {
            if let Some(seconds) = meta.unix_seconds {
                let span = Duration::from_secs(seconds.unsigned_abs());
                let when = if seconds < 0 {
                    UNIX_EPOCH.checked_sub(span)
                } else {
                    UNIX_EPOCH.checked_add(span)
                };
                restored = when.is_some_and(|time| tmp.as_file().set_modified(time).is_ok());
            }
            if restored {
                report.times_set += 1
            } else {
                report.times_unavailable += 1
            }
        }
        entry.filename = Some(target.clone());
        let mut saved = serde_json::to_value(&entry)?;
        saved["metadata"] = serde_json::to_value(&meta)?;
        saved["time_set"] = restored.into();
        let line = serde_json::to_vec(&saved)?;
        if line.len() >= 16384 {
            return Err(invalid("oversize organized manifest record"));
        }
        tmp.as_file().sync_all()?;
        cancel.check()?;
        tmp.persist_noclobber(destination.join(target))
            .map_err(|e| e.error)?;
        manifest.write_all(&line)?;
        manifest.write_all(b"\n")?;
        visit(&entry, &meta, restored)?;
        report.files += 1;
    }
    cancel.check()?;
    if report.files != stats.files {
        return Err(invalid("incomplete organized copy"));
    }
    stats.organized = true;
    out.finish(&stats)?;
    Ok(report)
}
