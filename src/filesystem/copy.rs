//! Recursive export from one pinned image. Select by a virtual path, then
//! recover by the reader's IDs. Host names have a separate, portable encoding.
use super::{Backup, Entry, Filesystem, Snapshot, detect_in, list_in, publish, recover_in, stage};
use crate::{Cancel, invalid};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, BufReader, BufWriter, Seek, Write},
    path::Path,
};

mod verify;
pub use verify::verify_copy;

#[derive(Clone, Debug)]
pub struct CopyOptions {
    /// Absolute, case-sensitive display path, using '/' as the only separator.
    pub path: String,
    pub deleted_only: bool,
    /// Maximum number of saved files, including empty ones.
    pub max_files: u64,
    /// Maximum total logical payload bytes, counting sparse holes.
    pub max_bytes: u64,
}

impl Default for CopyOptions {
    fn default() -> Self {
        Self {
            path: "/".into(),
            deleted_only: false,
            max_files: 100_000,
            max_bytes: u64::MAX,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopyRecord {
    pub entry: Entry,
    /// Encoded path relative to the fresh output directory.
    pub output: String,
    pub sha256: String,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopySummary {
    pub files: u64,
    pub bytes: u64,
    /// Matching files omitted as unrecoverable or over a quota.
    pub skipped: u64,
    /// True when at least one recoverable file exceeded a quota.
    pub limited: bool,
}

fn running(cancel: &Cancel) -> io::Result<()> {
    if cancel.cancelled() {
        return Err(io::Error::other("cancelled"));
    }
    Ok(())
}

fn selection(path: &str) -> io::Result<&str> {
    if path == "/" {
        return Ok("");
    }
    let path = path.strip_suffix('/').unwrap_or(path);
    if !path.starts_with('/')
        || path[1..]
            .split('/')
            .any(|p| matches!(p, "" | "." | "..") || p.contains(super::unsafe_label_char))
    {
        return Err(invalid("expected an absolute virtual path such as /Photos"));
    }
    Ok(path)
}

// The filesystem readers have streaming visitors. Keep only a temporary
// list of selected records on disk, so a damaged listing cannot publish a
// partial tree and a large tree does not pin all original names in memory.
fn plan(
    snapshot: &Snapshot,
    reader: Filesystem,
    base: u64,
    options: &CopyOptions,
    cancel: &Cancel,
    file: &mut File,
) -> io::Result<CopySummary> {
    let root = selection(&options.path)?;
    let mut found = root.is_empty();
    let mut summary = CopySummary::default();
    let mut queue = BufWriter::new(file);
    let mut result = Ok(());
    list_in(snapshot, reader, base, cancel, |e| {
        if result.is_err()
            || !e
                .path
                .strip_prefix(root)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        {
            return;
        }
        found = true;
        if e.directory || (options.deleted_only && !e.deleted) {
            return;
        }
        let over = summary.files >= options.max_files || e.size > options.max_bytes - summary.bytes;
        if !e.recoverable || over {
            summary.skipped += 1;
            summary.limited |= e.recoverable && over;
            return;
        }
        summary.files += 1;
        summary.bytes += e.size;
        result = json_line(&mut queue, &e);
    })?;
    result?;
    running(cancel)?;
    if !found {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "virtual path does not exist",
        ));
    }
    queue.flush()?;
    queue.rewind()?;
    Ok(summary)
}

fn json_line(out: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    out.write_all(&line)
}

fn directory(path: &Path) -> io::Result<()> {
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let mut builder = builder;
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

use crate::is_link;

fn check_dir(path: &Path) -> io::Result<()> {
    let meta = path.symlink_metadata()?;
    if !meta.is_dir() || is_link(&meta) {
        return Err(invalid("expected the private output directory"));
    }
    Ok(())
}

fn reserved(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || matches!(
        stem.as_bytes(),
        [b'C', b'O', b'M', b'0'..=b'9'] | [b'L', b'P', b'T', b'0'..=b'9']
    )
}

// Encode arbitrary labels into an ASCII subset independent of the host's
// Unicode normalization, device names, stream syntax and path separators.
fn component(raw: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    if raw.is_empty() {
        return "%empty".into();
    }
    let device = reserved(raw);
    let mut out = String::new();
    for (i, byte) in raw.bytes().enumerate() {
        let ordinary = byte.is_ascii_alphanumeric()
            || matches!(byte, b'_' | b'-')
            || (byte == b'.' && i != 0 && i + 1 < raw.len());
        if ordinary && !(device && i == 0) {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 15) as usize] as char);
        }
        if out.len() > 80 {
            out.truncate(41);
            // %h cannot occur in our %HH byte escapes. Keep a short, safe
            // file extension so tools can still recognize the saved file.
            out.push_str("%h");
            out.push_str(&format!("{:x}", Sha256::digest(raw.as_bytes()))[..24]);
            if let Some((_, ext)) = raw.rsplit_once('.')
                && (1..=12).contains(&ext.len())
                && ext.bytes().all(|byte| byte.is_ascii_alphanumeric())
            {
                out.push('.');
                out.push_str(ext);
            }
            break;
        }
    }
    out
}

#[derive(Default)]
struct Names {
    // Full directory paths are keyed by original spelling. Case folding
    // and collisions affect only the host-side path.
    dirs: HashMap<String, String>,
    used: HashSet<String>,
    sequence: u64,
}

impl Names {
    fn unique(&mut self, parent: &str, name: &str) -> String {
        let mut value = format!("{parent}/{name}");
        while !self.used.insert(value.to_ascii_lowercase()) {
            self.sequence += 1;
            let (stem, ext) = name.rfind('.').map_or((name, ""), |i| name.split_at(i));
            value = format!("{parent}/{stem}-copy-{}{ext}", self.sequence);
        }
        value
    }

    fn output(&mut self, dest: &Path, path: &str) -> io::Result<String> {
        check_dir(dest)?;
        check_dir(&dest.join("files"))?;
        self.encode(path, |parent, new| {
            if new {
                directory(&dest.join(parent))
            } else {
                check_dir(&dest.join(parent))
            }
        })
    }

    // The verifier uses the same deterministic name allocation without
    // invoking any directory creation or using a manifest path for I/O.
    fn encode(
        &mut self,
        path: &str,
        mut visit: impl FnMut(&str, bool) -> io::Result<()>,
    ) -> io::Result<String> {
        let (parent, file) = path
            .rsplit_once('/')
            .ok_or_else(|| invalid("missing virtual root"))?;
        let leaf = component(file);
        let mut parts = Vec::new();
        let mut len = leaf.len() + 6;
        for raw in parent.split('/').skip(1) {
            let name = component(raw);
            len += name.len() + 1;
            if len > 160 || parts.len() >= 12 {
                // A separate namespace avoids conflicts with real path names.
                parts.clear();
                parts.push(format!("%long-{:x}", Sha256::digest(parent.as_bytes())));
                break;
            }
            parts.push(name);
        }
        let mut key = String::new();
        let mut parent = "files".to_owned();
        for name in parts {
            key.push('/');
            key.push_str(&name);
            if let Some(existing) = self.dirs.get(&key) {
                parent.clone_from(existing);
                visit(&parent, false)?;
            } else {
                parent = self.unique(&parent, &name);
                visit(&parent, true)?;
                self.dirs.insert(key.clone(), parent.clone());
            }
        }
        Ok(self.unique(&parent, &leaf))
    }
}

/// Copy selected recoverable files to a new directory. The visitor receives
/// each completed manifest record. Cancellation or failure leaves previously
/// completed files in place and never publishes a success summary.
pub fn copy(
    image: &Path,
    base: u64,
    destination: &Path,
    options: &CopyOptions,
    cancel: &Cancel,
    visit: impl FnMut(CopyRecord),
) -> io::Result<CopySummary> {
    running(cancel)?;
    let snapshot = Snapshot::open(image)?;
    let reader = detect_in(&snapshot, base, cancel)?;
    copy_in(snapshot, reader, base, destination, options, cancel, visit)
}

/// Use one validated backup boot record for both the recursive listing and
/// recovery. Only the requested output tree is written.
pub fn copy_with_backup(
    image: &Path,
    base: u64,
    backup: Backup,
    destination: &Path,
    options: &CopyOptions,
    cancel: &Cancel,
    visit: impl FnMut(CopyRecord),
) -> io::Result<CopySummary> {
    running(cancel)?;
    let (snapshot, reader) = backup.open(image, base, cancel)?;
    copy_in(snapshot, reader, base, destination, options, cancel, visit)
}

pub(crate) fn copy_in(
    snapshot: Snapshot,
    reader: Filesystem,
    base: u64,
    destination: &Path,
    options: &CopyOptions,
    cancel: &Cancel,
    mut visit: impl FnMut(CopyRecord),
) -> io::Result<CopySummary> {
    let absolute = std::path::absolute(destination)?;
    let destination = absolute.as_path();
    // stage() verifies absence, including dangling symlinks. Use the temporary
    // file only as a private queue and create the directory without replacement.
    let mut queue = stage(destination)?.into_file();
    let summary = plan(&snapshot, reader, base, options, cancel, &mut queue)?;
    snapshot.check()?;
    directory(destination)?;
    directory(&destination.join("files"))?;
    let mut manifest = File::create_new(destination.join("manifest.jsonl"))?;
    let mut names = Names::default();
    let mut files = 0;
    let mut bytes = 0;
    let entries = serde_json::Deserializer::from_reader(BufReader::new(queue)).into_iter::<Entry>();
    for entry in entries {
        running(cancel)?;
        snapshot.check()?;
        let entry = entry?;
        if files >= summary.files
            || entry.size > summary.bytes - bytes
            || entry.filesystem != reader
        {
            return Err(invalid("inconsistent filesystem copy queue"));
        }
        let output = names.output(destination, &entry.path)?;
        let path = destination.join(&output);
        let sha256 = recover_in(&snapshot, reader, base, entry.id, &path, cancel)?;
        if path.symlink_metadata()?.len() != entry.size {
            return Err(invalid("copied file has an unexpected length"));
        }
        files += 1;
        bytes += entry.size;
        let record = CopyRecord {
            entry,
            output,
            sha256,
        };
        json_line(&mut manifest, &record)?;
        visit(record);
    }
    if files != summary.files || bytes != summary.bytes {
        return Err(invalid("incomplete filesystem copy queue"));
    }
    running(cancel)?;
    manifest.sync_all()?;
    check_dir(destination)?;
    let finish = destination.join("summary.json");
    let mut tmp = stage(&finish)?;
    json_line(&mut tmp, &summary)?;
    publish(tmp, &finish, &snapshot, cancel)?;
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaped_components_do_not_depend_on_host_path_rules() {
        let mut seen = HashSet::new();
        for name in [
            "",
            ".",
            "..",
            "C:",
            "a/b",
            "a\\b",
            "file:ads",
            "COM1.txt",
            "Lpt9.DAT",
            "LPT¹",
            "COM².txt",
            "NUL.tar.gz",
            "aux",
            "aux.",
            "AUX ",
            "PRN",
            "CONIN$",
            "CONOUT$",
            "⚠️",
            "w\u{202e}x",
            "%41",
            "A",
        ] {
            let safe = component(name);
            assert!(!safe.is_empty());
            assert!(safe.is_ascii());
            assert!(!safe.starts_with('.'));
            assert!(!safe.ends_with([' ', '.']));
            assert!(
                safe.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-%".contains(&b))
            );
            assert!(!reserved(&safe));
            assert!(seen.insert(safe.to_ascii_lowercase()));
        }
        let long = component(&format!("{}.png", "摄影".repeat(200)));
        assert!(long.len() <= 80);
        assert!(long.ends_with(".png"));
    }

    #[test]
    fn reused_directories_collisions_and_deep_paths() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        directory(&dir.path().join("files"))?;
        let mut names = Names::default();
        let mut path = |p: &str| names.output(dir.path(), p);
        assert_eq!(path("/Case/data")?, "files/Case/data");
        assert_eq!(path("/case/data")?, "files/case-copy-1/data");
        assert_eq!(path("/case/data")?, "files/case-copy-1/data-copy-2");
        assert_eq!(path("/Case/Data")?, "files/Case/Data-copy-3");
        let fork = path("/Case/data/..namedfork/rsrc")?;
        assert_eq!(fork, "files/Case/data-copy-4/%2E.namedfork/rsrc");
        let deep = path(&format!("{}/file.txt", "/nested".repeat(100)))?;
        assert!(deep.starts_with("files/%long-"));
        assert!(deep.ends_with("/file.txt"));
        assert!(deep.len() <= 160);
        Ok(())
    }
}
