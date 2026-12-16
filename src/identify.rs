//! Identify the file at byte zero, independently of its name and suffix.
use crate::{Cancel, Integrity, Options, View, catalog, invalid, source::Snapshot, tga};
use serde::Serialize;
use std::{cmp::Reverse, io, path::Path, sync::atomic::AtomicU64};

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
/// Scan and recovery settings are ignored. In addition to the scan selectors,
/// `tga` accepts a limited set of footer-validated TGA 2.0 files.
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
    tga: bool,
    span: usize,
}
impl<'a> Matcher<'a> {
    fn new(opts: &'a Options) -> io::Result<Self> {
        if opts.max_file_size == 0 {
            return Err(invalid("max_file_size must be positive"));
        }
        let mut scan = opts.clone();
        scan.formats.retain(|key| key != "tga");
        let mut signatures = catalog::signatures(&scan)?;
        if signatures.iter().any(|s| s.key == "tga") {
            return Err(invalid("tga is reserved for built-in file identification"));
        }
        let tga = opts.formats.is_empty() || opts.formats.len() != scan.formats.len();
        if !opts.formats.is_empty() && scan.formats.is_empty() {
            signatures.clear();
        }
        signatures.sort_by_key(|s| (!s.structured, Reverse(s.magic.len())));
        let span = signatures
            .iter()
            .map(|s| s.offset + s.magic.len())
            .max()
            .unwrap_or(0);
        Ok(Self {
            opts,
            signatures,
            tga,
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
        let opts = self.opts;
        if self.tga
            && let Some(size) = tga::size(v)?
        {
            return Ok(Some(Identification {
                family: "tga".into(),
                extension: "tga".into(),
                size,
                file_size,
                integrity: Integrity::Structural,
            }));
        }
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
                        if matches!(e.integrity, Integrity::Checksum | Integrity::Structural) {
                            return Ok(Some(hit));
                        }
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
    use std::fs;
    fn link(m: &fs::Metadata) -> bool {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            m.file_attributes() & 0x400 != 0
        }
        #[cfg(not(windows))]
        m.is_symlink()
    }
    cancel.check()?;
    let root = dir.symlink_metadata()?;
    if !root.is_dir() || link(&root) {
        return Err(invalid("expected an ordinary directory"));
    }
    let matcher = Matcher::new(opts)?;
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
            if count >= opts.max_files {
                return Err(invalid("file count limit exceeded"));
            }
            let relative = path
                .strip_prefix(dir)
                .map_err(|_| invalid("unexpected file location"))?;
            visit(relative, matcher.file(&path, cancel)?)?;
            count += 1;
        }
    }
    Ok(count)
}
