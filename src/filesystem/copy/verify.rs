//! Verify a stable local copy tree without trusting any path from the
//! manifest. Read only expected, ordinary files under expected directories.
use super::{CopyRecord, CopySummary, Names, check_dir, is_link, running, selection};
use crate::{Cancel, Verification, invalid};
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, Metadata},
    io::{self, BufRead, BufReader, Read},
    path::Path,
};

const MAX_LINE: usize = 128 * 1024;
// Bound memory for case-insensitive name allocation and the expected tree.
// An entry includes either one file or one intermediate directory.
const MAX_NAMES: usize = 1_000_000;
const MAX_SUMMARY: u64 = 16 * 1024;

fn ordinary(meta: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return false;
        }
    }
    meta.is_file() && !is_link(meta)
}

fn regular(path: &Path) -> io::Result<File> {
    if !ordinary(&path.symlink_metadata()?) {
        return Err(invalid("expected an ordinary filesystem copy file"));
    }
    let file = File::open(path)?;
    if !ordinary(&file.metadata()?) {
        return Err(invalid("unexpected copy file type"));
    }
    Ok(file)
}

// serde can also deserialize an ordered array into a struct. Require the
// JSON object schema and decode directly from bytes to reject duplicate keys.
fn object<T: DeserializeOwned>(bytes: &[u8]) -> io::Result<T> {
    if bytes.trim_ascii_start().first() != Some(&b'{') {
        return Err(invalid("expected a filesystem copy JSON object"));
    }
    // A bracket inside a display name is legitimate. Only inspect the
    // nested shape if an array could actually be present.
    if bytes.contains(&b'[')
        && serde_json::from_slice::<serde_json::Value>(bytes)?
            .get("entry")
            .is_some_and(|e| !e.is_object())
    {
        return Err(invalid("expected a filesystem entry object"));
    }
    Ok(serde_json::from_slice(bytes)?)
}

#[derive(Default)]
struct Expected {
    files: HashMap<String, (u64, String)>,
    dirs: HashSet<String>,
    count: u64,
    bytes: u64,
}

fn expected(dir: &Path, cancel: &Cancel) -> io::Result<Expected> {
    let mut reader = BufReader::new(regular(&dir.join("manifest.jsonl"))?);
    let mut names = Names::default();
    let mut line = Vec::new();
    let mut result = Expected::default();
    let mut filesystem = None;
    loop {
        running(cancel)?;
        line.clear();
        let n = reader
            .by_ref()
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        if n > MAX_LINE || line.last() != Some(&b'\n') {
            return Err(invalid("oversized or unfinished filesystem copy record"));
        }
        let record: CopyRecord = object(&line)?;
        let e = record.entry;
        if e.directory
            || !e.recoverable
            || e.path.ends_with('/')
            || selection(&e.path).is_err()
            || filesystem.is_some_and(|kind| kind != e.filesystem)
            || record.sha256.len() != 64
            || !record
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        {
            return Err(invalid("invalid filesystem copy record"));
        }
        filesystem = Some(e.filesystem);
        let name = names.encode(&e.path, |_, _| Ok(()))?;
        if name != record.output {
            return Err(invalid("unexpected or duplicate filesystem copy path"));
        }
        if names.used.len() > MAX_NAMES {
            return Err(invalid("filesystem copy verification name limit exceeded"));
        }
        result.count += 1;
        result.bytes = result
            .bytes
            .checked_add(e.size)
            .ok_or_else(|| invalid("filesystem copy size overflow"))?;
        result.files.insert(name, (e.size, record.sha256));
    }
    result.dirs = names.dirs.into_values().collect();
    Ok(result)
}

fn matches_summary(dir: &Path, expected: &Expected) -> io::Result<bool> {
    let file = match regular(&dir.join("summary.json")) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.take(MAX_SUMMARY + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_SUMMARY {
        return Err(invalid("oversized filesystem copy summary"));
    }
    let summary: CopySummary = object(&bytes)?;
    Ok(summary.files == expected.count
        && summary.bytes == expected.bytes
        && (!summary.limited || summary.skipped > 0)
        && summary.files.checked_add(summary.skipped).is_some())
}

fn matches_file(
    path: &Path,
    size: u64,
    sha256: &str,
    buf: &mut [u8],
    cancel: &Cancel,
) -> io::Result<bool> {
    let mut file = regular(path)?;
    let before = file.metadata()?;
    if before.len() != size {
        return Ok(false);
    }
    let mut hash = Sha256::new();
    let mut remaining = size;
    while remaining != 0 {
        running(cancel)?;
        let n = remaining.min(buf.len() as u64) as usize;
        file.read_exact(&mut buf[..n])?;
        hash.update(&buf[..n]);
        remaining -= n as u64;
    }
    let after = file.metadata()?;
    Ok(after.len() == size
        && after.modified().ok() == before.modified().ok()
        && format!("{:x}", hash.finalize()) == sha256)
}

fn failed(report: &mut Verification, name: String) {
    report.failed += 1;
    if report.examples.len() < 10 {
        report.examples.push(name);
    }
}

/// Verify an fs-copy directory, its SHA-256 records and completion summary.
/// Unexpected directories count as one extra entry and are never traversed.
/// This checks consistency with a local manifest, not its authenticity.
pub fn verify_copy(dir: &Path, cancel: &Cancel) -> io::Result<Verification> {
    running(cancel)?;
    // Strip trailing separators before symlink_metadata. On Unix an
    // explicit trailing separator can force a link to be followed.
    let root = dir.components().collect::<std::path::PathBuf>();
    let dir = root.as_path();
    check_dir(dir)?;
    check_dir(&dir.join("files"))?;
    let mut wanted = expected(dir, cancel)?;
    let mut report = Verification {
        checked: wanted.count,
        failed: 0,
        extra: 0,
        completed: matches_summary(dir, &wanted)?,
        examples: Vec::new(),
    };
    let mut buf = vec![0; 128 * 1024];
    let mut pending = vec![String::new()];
    wanted.dirs.insert("files".into());
    while let Some(parent) = pending.pop() {
        running(cancel)?;
        let path = dir.join(&parent);
        check_dir(&path)?;
        for item in fs::read_dir(&path)? {
            running(cancel)?;
            let item = item?;
            let Ok(name) = item.file_name().into_string() else {
                report.extra += 1;
                continue;
            };
            let name = if parent.is_empty() {
                if matches!(name.as_str(), "manifest.jsonl" | "summary.json") {
                    continue;
                }
                name
            } else {
                format!("{parent}/{name}")
            };
            // Match exact directory-entry spelling even on case-insensitive
            // hosts. Only paths produced by read_dir are opened.
            if let Some((size, digest)) = wanted.files.remove(&name) {
                let file = item.path();
                if !ordinary(&file.symlink_metadata()?)
                    || !matches_file(&file, size, &digest, &mut buf, cancel)?
                {
                    failed(&mut report, name);
                }
            } else if wanted.dirs.remove(&name) {
                let meta = item.path().symlink_metadata()?;
                if meta.is_dir() && !is_link(&meta) {
                    pending.push(name);
                } else {
                    // All children will remain unmatched and fail below.
                    report.extra += 1;
                }
            } else {
                report.extra += 1;
            }
        }
    }
    for name in wanted.files.into_keys() {
        running(cancel)?;
        failed(&mut report, name);
    }
    if !wanted.dirs.is_empty() {
        report.completed = false;
    }
    running(cancel)?;
    Ok(report)
}
