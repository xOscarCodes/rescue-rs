//! Identify the file at byte zero, independently of its name and suffix.
use crate::{Cancel, Integrity, Options, View, catalog, invalid, source::Snapshot};
use serde::Serialize;
mod batch;
mod legacy;
mod only;
pub use batch::{FileLabel, IdentifyRequest};
use std::{io, path::Path, sync::atomic::AtomicU64};

/// A recognized file prefix. Compare the two lengths before assuming that the
/// whole file was recognized. Estimates and partial matches are tentative.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Identification {
    /// Format selector (e.g. `riff`).
    pub family: String,
    /// More specific type where available (e.g. `wav`).
    pub extension: String,
    /// Number of bytes attributed to this type, capped by the probe limit.
    pub size: u64,
    /// Full length of the input on disk.
    pub file_size: u64,
    pub integrity: Integrity,
}

/// Identify one regular file by its contents at byte zero. Unknown files return
/// `Ok(None)`. EWF segments are read literally, without opening adjacent files.
///
/// Honors `formats`, `extended`, `signature_file`, `partial` and `max_file_size`.
/// Scan and recovery settings are ignored. Identification accepts supported
/// footer-validated TGA 2.0 files by default, even without extended mode.
pub fn identify(
    path: &Path,
    opts: &Options,
    cancel: &Cancel,
) -> io::Result<Option<Identification>> {
    Matcher::new(opts)?.file(path, cancel)
}

struct Matcher<'a> {
    opts: &'a Options,
    signatures: Vec<crate::Signature>,
    span: usize,
}
impl<'a> Matcher<'a> {
    fn new(opts: &'a Options) -> io::Result<Self> {
        if opts.max_file_size == 0 {
            return Err(invalid("max_file_size must be positive"));
        }
        let mut signatures = catalog::identify_signatures(opts)?;
        // Preserve precedence of the footer-validated reader at byte zero.
        signatures.sort_by_key(|s| (s.key != "tga", catalog::priority(s)));
        let span = signatures
            .iter()
            .map(|s| s.offset + s.magic.len())
            .max()
            .unwrap_or(0);
        Ok(Self {
            opts,
            signatures,
            span,
        })
    }
    fn file(&self, path: &Path, cancel: &Cancel) -> io::Result<Option<Identification>> {
        cancel.check()?;
        let opts = self.opts;
        let input = Snapshot::raw(path)?;
        let limit = input.size.min(opts.max_file_size);
        // Same aggregate read budget as scanning an equivalent range.
        let budget = AtomicU64::new(limit.saturating_mul(16).saturating_add(64 << 20));
        let view = View::new(&input.file, 0, limit, cancel)?.with_probe_budget(&budget);
        let result = self.classify(&view, input.size)?;
        input.check()?;
        Ok(result)
    }

    fn classify(&self, v: &View<'_>, file_size: u64) -> io::Result<Option<Identification>> {
        self.classify_as(v, file_size, false)
    }

    fn classify_as(
        &self,
        v: &View<'_>,
        file_size: u64,
        upstream_labels: bool,
    ) -> io::Result<Option<Identification>> {
        let opts = self.opts;
        let mut header = vec![0; v.len().min(self.span.max(512) as u64) as usize];
        v.read_at(0, &mut header)?;
        let matching = self.signatures.iter().filter(|s| {
            header
                .get(s.offset..)
                .is_some_and(|b| b.starts_with(&s.magic))
                && (!s.structured || catalog::prefilter(&s.key, &header))
        });

        let mut fallback = None;
        for sig in matching {
            let minimum = (sig.offset + sig.magic.len()) as u64;
            let mut hit = Identification {
                family: sig.key.clone(),
                extension: sig.key.clone(),
                size: v.len(),
                file_size,
                integrity: Integrity::Estimated,
            };
            if sig.structured {
                match catalog::probe(sig, v) {
                    Ok(Some(e)) if (minimum..=v.len()).contains(&e.size) => {
                        hit.extension = e.extension;
                        hit.size = e.size;
                        hit.integrity = e.integrity;
                        if e.integrity == Integrity::Estimated && !opts.extended {
                            continue;
                        }
                    }
                    Ok(_) => continue,
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                        if !opts.partial {
                            continue;
                        }
                        hit.integrity = Integrity::Partial;
                    }
                    Err(e) => return Err(e),
                }
            }
            if upstream_labels {
                // Preserve the case and punctuation of the upstream label
                // while keeping portable canonical selectors for recovery.
                match (sig.key.as_str(), hit.extension.as_str()) {
                    ("db", "db") if sig.offset == 0 => hit.extension = "DB".into(),
                    ("cp", "cp") => hit.extension = "cp_".into(),
                    ("dsstore", "dsstore") => hit.extension = "DS_Store".into(),
                    ("myi", "myi") => hit.extension = "MYI".into(),
                    _ => (),
                }
            }
            if matches!(hit.integrity, Integrity::Checksum | Integrity::Structural) {
                return Ok(Some(hit));
            }
            // A later parser can still supply a structural or checksum match.
            fallback.get_or_insert(hit);
        }
        Ok(fallback)
    }
}

/// Identify regular files beneath a trusted, stable directory in filesystem
/// order. The visitor receives paths relative to that directory. This stream
/// never follows directory or file links. I/O errors are returned to callers.
pub fn identify_tree(
    dir: &Path,
    opts: &Options,
    cancel: &Cancel,
    mut visit: impl FnMut(&Path, Option<Identification>) -> io::Result<()>,
) -> io::Result<u64> {
    cancel.check()?;
    let matcher = Matcher::new(opts)?;
    walk(dir, opts.max_files, cancel, |path, relative| {
        visit(relative, matcher.file(path, cancel)?)
    })
}

fn walk(
    dir: &Path,
    max_files: u64,
    cancel: &Cancel,
    mut visit: impl FnMut(&Path, &Path) -> io::Result<()>,
) -> io::Result<u64> {
    use crate::is_link as link;
    use std::fs;
    cancel.check()?;
    let root = dir.symlink_metadata()?;
    if !root.is_dir() || link(&root) {
        return Err(invalid("expected an ordinary directory"));
    }
    let mut count = 0;
    let mut stack = vec![fs::read_dir(dir)?];
    while let Some(level) = stack.last_mut() {
        cancel.check()?;
        let Some(next) = level.next() else {
            stack.pop();
            continue;
        };
        let path = next?.path();
        let meta = path.symlink_metadata()?;
        if link(&meta) {
            continue;
        }
        if meta.is_dir() {
            if stack.len() >= 64 {
                return Err(invalid("directory depth exceeds 64"));
            }
            stack.push(fs::read_dir(&path)?);
        } else if meta.is_file() {
            if count >= max_files {
                return Err(invalid("file count limit exceeded"));
            }
            let relative = path
                .strip_prefix(dir)
                .map_err(|_| invalid("unexpected file location"))?;
            visit(&path, relative)?;
            count += 1;
        }
    }
    Ok(count)
}
