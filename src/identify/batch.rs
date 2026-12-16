//! Identify files and directories using case-sensitive PhotoRec selectors.
//! An identification-only header is never a carve or evidence of a file end.
mod raw;
mod registration;
use super::*;
use std::{collections::BTreeSet, path::PathBuf};

/// A label at byte zero. `size` is present only for checked boundaries,
/// and `integrity` is absent for header-only identification.
#[derive(Debug, Clone, Serialize)]
pub struct FileLabel {
    pub family: String,
    pub extension: String,
    pub file_size: u64,
    pub size: Option<u64>,
    pub integrity: Option<Integrity>,
    pub time: Option<String>,
    pub time_source: Option<String>,
}

impl FileLabel {
    fn header(family: &str, extension: impl Into<String>, file_size: u64) -> Self {
        Self {
            family: family.into(),
            extension: extension.into(),
            file_size,
            size: None,
            integrity: None,
            time: None,
            time_source: None,
        }
    }
}

/// The `fidentify` workflow. Paths are explicit, and the file limit applies
/// across all inputs. Unknown selectors fail before the first file is read.
#[derive(Debug, Clone)]
pub struct IdentifyRequest {
    pub hints: Vec<String>,
    pub check: bool,
    pub time: bool,
    pub max_files: u64,
    pub max_file_size: u64,
}
impl Default for IdentifyRequest {
    fn default() -> Self {
        Self {
            hints: Vec::new(),
            check: false,
            time: false,
            max_files: 100_000,
            max_file_size: Options::default().max_file_size,
        }
    }
}

#[derive(serde::Deserialize)]
struct Rule<'a> {
    hint: &'a str,
    key: &'a str,
    recover: bool,
}

impl IdentifyRequest {
    /// Call `visit` once per regular file, including unknowns. The visitor
    /// receives the zero-based input index and a relative path. For a file
    /// input, the relative path is its name. Directory links are skipped.
    pub fn run(
        &self,
        paths: &[PathBuf],
        cancel: &Cancel,
        mut visit: impl FnMut(usize, &Path, Option<FileLabel>) -> io::Result<()>,
    ) -> io::Result<u64> {
        cancel.check()?;
        if paths.is_empty()
            || paths.len() > 515
            || self.hints.len() > 515
            || self.max_files == 0
            || self.max_file_size == 0
        {
            return Err(invalid(
                "supply 1–515 inputs, up to 515 hints and positive file limits",
            ));
        }
        let mut keys = BTreeSet::new();
        if !self.hints.is_empty() {
            let rules: Vec<Rule<'_>> = serde_json::from_str(include_str!("../signatures.json"))
                .expect("checked-in PhotoRec registration inventory");
            for hint in &self.hints {
                let mut selected = false;
                for rule in rules.iter().filter(|r| r.hint == hint) {
                    selected = true;
                    if rule.recover {
                        keys.insert(rule.key.to_owned());
                    }
                }
                if !selected {
                    return Err(invalid(format!("unknown fidentify selector {hint:?}")));
                }
            }
        }
        let all = self.hints.is_empty();
        let opts = Options {
            formats: keys.into_iter().collect(),
            extended: true,
            max_file_size: self.max_file_size,
            ..Options::default()
        };
        let mut matcher = (all || !opts.formats.is_empty())
            .then(|| Matcher::new(&opts))
            .transpose()?;
        if let Some(m) = &mut matcher {
            // Restrict fidentify to upstream registrations. Keep Rust-only
            // AAC, TGA and supplemental bytecode signatures for identify/scan.
            m.signatures.retain(|s| {
                if matches!(s.key.as_str(), "aac" | "tga") || crate::boundaries::supplemental(s) {
                    return false;
                }
                // DB is at byte zero and Berkeley DB is at byte 12.
                all || s.key != "db"
                    || self
                        .hints
                        .iter()
                        .any(|h| h == if s.offset == 0 { "DB" } else { "db" })
            });
        }
        let mut count = 0;
        for (i, path) in paths.iter().enumerate() {
            cancel.check()?;
            let meta = path.symlink_metadata()?;
            if crate::is_link(&meta) || !(meta.is_file() || meta.is_dir()) {
                return Err(invalid("expected ordinary files or directories"));
            }
            let mut inspect = |file: &Path, name: &Path| {
                cancel.check()?;
                let input = Snapshot::raw(file)?;
                let limit = input.size.min(self.max_file_size);
                let budget = AtomicU64::new(limit.saturating_mul(16).saturating_add(64 << 20));
                let view = View::new(&input.file, 0, limit, cancel)?.with_probe_budget(&budget);
                let label = self.label(&view, input.size, matcher.as_ref())?;
                cancel.check()?;
                input.check()?;
                visit(i, name, label)
            };
            if meta.is_dir() {
                count += walk(path, self.max_files - count, cancel, &mut inspect)?;
            } else {
                if count >= self.max_files {
                    return Err(invalid("file count limit exceeded"));
                }
                inspect(
                    path,
                    Path::new(
                        path.file_name()
                            .ok_or_else(|| invalid("missing filename"))?,
                    ),
                )?;
                count += 1;
            }
        }
        Ok(count)
    }

    fn label(
        &self,
        view: &View<'_>,
        file_size: u64,
        matcher: Option<&Matcher<'_>>,
    ) -> io::Result<Option<FileLabel>> {
        // fidentify takes the first successful header by signature offset.
        // A later validation failure does not restart its search. In
        // particular a 48-byte zero prefix wins over later-offset headers.
        // Keep this rule out of ordinary identify and carving.
        if !view.is_empty() && (self.hints.is_empty() || self.hints.iter().any(|h| h == "dovecot"))
        {
            // The reference fills the missing tail of its first block with
            // zeroes, even for inputs shorter than this registration.
            let first = raw::prefix::<48>(view)?;
            if first == [0; 48] {
                if (self.check || self.time)
                    && (view.len() < 48 || crate::remain::probe("dovecot", view)?.is_none())
                {
                    return Ok(None);
                }
                return Ok(Some(FileLabel::header("dovecot", "dovecot", file_size)));
            }
        }
        let matched = matcher
            .map(|m| m.classify_as(view, file_size, true))
            .transpose()?
            .flatten();
        // The Rust DPX, FITS and Netpbm readers also accept complete images
        // outside the C callbacks' narrower header requirements.
        if let Some(hit) = &matched
            && !raw::registered(view, &hit.family)?
        {
            return Ok(None);
        }
        // Plain fidentify can label incomplete files. Its byte-zero callbacks
        // can also give a more specific suffix than a successful boundary
        // reader. Never transfer integrity to a different header-only label.
        if !self.check
            && !self.time
            && let Some((family, extension)) = raw::identify(view, &self.hints, matched.is_none())?
        {
            let integrity = matched
                .filter(|hit| hit.family == family && hit.extension == extension)
                .map(|hit| hit.integrity);
            return Ok(Some(FileLabel {
                integrity,
                ..FileLabel::header(family, extension, file_size)
            }));
        }
        let mut label = if let Some(hit) = matched {
            let measured = matches!(hit.integrity, Integrity::Structural | Integrity::Checksum);
            Some(FileLabel {
                extension: hit.extension,
                family: hit.family,
                file_size,
                integrity: Some(hit.integrity),
                size: (self.check && measured).then_some(hit.size),
                time: None,
                time_source: None,
            })
        } else {
            let header = match only::identify(view, &self.hints)? {
                Some(pair) => Some(pair),
                None => legacy::identify(view, &self.hints, self.check || self.time)?,
            };
            header.map(|(key, ext)| FileLabel::header(key, ext, file_size))
        };
        if self.check {
            label = raw::checked(view, &self.hints, file_size, label)?;
        }
        label = registration::refine(view, &self.hints, self.check || self.time, file_size, label)?;
        let Some(mut label) = label else {
            return Ok(None);
        };
        if self.time {
            let md = crate::metadata::read_view(view)?;
            label.time = md.date;
            label.time_source = md.date_source;
        }
        Ok(Some(label))
    }
}
