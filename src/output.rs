//! A run owns a fresh output directory. The caller controls and trusts its parent.
use crate::*;
mod organize;
pub use organize::{Organization, organize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    path::Path,
};

fn name(offset: u64, ext: &str, integrity: Integrity, fragmented: bool) -> io::Result<String> {
    if !(1..=16).contains(&ext.len()) || !ext.bytes().all(|c| c.is_ascii_alphanumeric()) {
        return Err(invalid("invalid file extension"));
    }
    let suffix = match integrity {
        Integrity::Partial => ".partial",
        Integrity::Estimated => ".estimated",
        _ if fragmented => ".fragmented",
        _ => "",
    };
    Ok(format!("f{offset:016x}{suffix}.{ext}"))
}
pub(crate) fn copy_hash(reader: impl Read, writer: impl Write) -> io::Result<(String, u64)> {
    copy_reporting(reader, writer, |_| {}, None)
}
fn copy_reporting(
    mut reader: impl Read,
    mut writer: impl Write,
    mut progress: impl FnMut(u64),
    cancel: Option<&Cancel>,
) -> io::Result<(String, u64)> {
    let mut hash = Sha256::new();
    let mut buf = vec![0; 128 * 1024];
    let mut size = 0u64;
    loop {
        if let Some(c) = cancel {
            c.check()?
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n])?;
        hash.update(&buf[..n]);
        size += n as u64;
        progress(size);
    }
    Ok((format!("{:x}", hash.finalize()), size))
}
pub(crate) struct Output {
    dest: Option<(PathBuf, File)>,
    model: Option<ai::Model>,
    _guard: Option<File>,
    previous: Option<resume::Previous>,
}
impl Output {
    pub fn for_run(
        dst: Option<&Path>,
        previous: Option<&Path>,
        opts: &Options,
        cancel: &Cancel,
        describe: impl FnOnce(Option<&ai::Model>) -> io::Result<resume::Header>,
    ) -> io::Result<Self> {
        let mut output = Self::new(None, opts)?;
        if let Some(path) = dst {
            let header = describe(output.model.as_ref())?;
            output.previous = previous
                .map(|dir| resume::Previous::open(dir, path, &header, cancel))
                .transpose()?;
            output.dest = Some(Self::create(path)?);
            output._guard = Some(header.write(path)?);
        }
        Ok(output)
    }

    pub fn new(dst: Option<&Path>, opts: &Options) -> io::Result<Self> {
        Ok(Self {
            dest: dst.map(Self::create).transpose()?,
            model: opts.ai_model.as_deref().map(ai::Model::open).transpose()?,
            _guard: None,
            previous: None,
        })
    }

    fn create(path: &Path) -> io::Result<(PathBuf, File)> {
        let dir = fs::DirBuilder::new();
        #[cfg(unix)]
        let mut dir = dir;
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dir.mode(0o700);
        }
        dir.create(path).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!(
                    "cannot create new output directory {} ({e})",
                    path.display()
                ),
            )
        })?;
        Ok((
            path.to_owned(),
            File::create_new(path.join("manifest.jsonl"))?,
        ))
    }
    pub fn publish(
        &mut self,
        v: &View<'_>,
        offset: u64,
        extent: &Extent,
        progress: impl FnMut(u64),
    ) -> io::Result<Finding> {
        if extent.size == 0
            || extent.size > v.len()
            || (!v.runs().is_empty() && extent.size != v.len())
        {
            return Err(invalid("invalid extent"));
        }
        let mut finding = Finding {
            offset,
            size: extent.size,
            extension: extent.extension.clone(),
            integrity: extent.integrity,
            fragments: v
                .runs()
                .iter()
                .map(|r| Fragment {
                    offset: offset + r.offset,
                    size: r.size,
                })
                .collect(),
            sha256: None,
            filename: None,
            prediction: self
                .model
                .as_ref()
                .map(|m| m.predict(v.clone().take(extent.size)))
                .transpose()?,
        };
        if let Some((dir, manifest)) = &mut self.dest {
            let filename = name(
                offset,
                &extent.extension,
                extent.integrity,
                !v.runs().is_empty(),
            )?;
            let saved = match &self.previous {
                Some(previous) => previous.file(&filename, extent.size)?,
                None => None,
            };
            let mut tmp = tempfile::NamedTempFile::new_in(&*dir)?;
            let image = v.clone().take(extent.size);
            let (hash, size) = if let Some(saved) = saved {
                let checked = resume::Compared {
                    saved,
                    image,
                    buffer: Vec::new(),
                };
                copy_reporting(checked, &mut tmp, progress, None)?
            } else {
                copy_reporting(image, &mut tmp, progress, None)?
            };
            if size != extent.size {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            finding.sha256 = Some(hash);
            let path = dir.join(&filename);
            finding.filename = Some(filename);
            let mut line = serde_json::to_vec(&finding)?;
            line.push(b'\n');
            if let Some(previous) = &mut self.previous {
                previous.check_row(&line, &finding)?;
            }
            tmp.as_file().sync_all()?;
            if v.cancelled() {
                return Err(io::Error::other("cancelled"));
            }
            tmp.persist_noclobber(path).map_err(|e| e.error)?;
            manifest.write_all(&line)?;
        }
        Ok(finding)
    }
    pub fn finish(&mut self, stats: &Stats) -> io::Result<()> {
        if !stats.cancelled
            && let Some(previous) = &mut self.previous
        {
            previous.check_end()?;
        }
        if let Some((dir, manifest)) = &self.dest {
            manifest.sync_all()?;
            let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
            serde_json::to_writer_pretty(&mut tmp, stats)?;
            tmp.as_file().sync_all()?;
            tmp.persist_noclobber(dir.join("summary.json"))
                .map_err(|e| e.error)?;
            #[cfg(unix)]
            File::open(dir)?.sync_all()?;
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct Verification {
    pub checked: u64,
    pub failed: u64,
    pub extra: u64,
    pub completed: bool,
    pub examples: Vec<String>,
}
impl Verification {
    pub fn ok(&self) -> bool {
        self.failed == 0 && self.extra == 0 && self.completed
    }
}
fn regular(path: &Path) -> io::Result<File> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || is_link(&meta) {
        return Err(invalid("expected a regular file"));
    }
    File::open(path)
}
/// Stream a manifest in source order, checking all recovered bytes against SHA-256.
/// Treat a directory with no successful summary (including cancellation) as incomplete.
/// The manifest is local evidence of the run, not a cryptographic signature.
pub fn verify(dir: &Path) -> io::Result<Verification> {
    verify_with_cancel(dir, &Cancel::default())
}
/// Verify a run with cancellation between each manifest row and 128 KiB read.
pub fn verify_with_cancel(dir: &Path, cancel: &Cancel) -> io::Result<Verification> {
    cancel.check()?;
    match fs::symlink_metadata(dir.join("files")) {
        Ok(_) => filesystem::verify_copy(dir, cancel),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            Ok(verify_entries(dir, cancel, |_| Ok(()))?.0)
        }
        Err(e) => Err(e),
    }
}

/// Visit rows as they pass individual verification. Callers must wait for the
/// final directory and summary checks before publishing any derived report.
pub(crate) fn verify_entries(
    dir: &Path,
    cancel: &Cancel,
    mut visit: impl FnMut(&Finding) -> io::Result<()>,
) -> io::Result<(Verification, Option<Stats>)> {
    cancel.check()?;
    let mut result = Verification {
        checked: 0,
        failed: 0,
        extra: 0,
        completed: false,
        examples: vec![],
    };
    let mut lines = BufReader::new(regular(&dir.join("manifest.jsonl"))?);
    let mut line = Vec::new();
    let mut last = None;
    let mut first = None;
    let mut max_end = 0u64;
    let mut bytes = 0u64;
    let mut seen = 0u64;
    let mut fragmented = 0u64;
    let mut named = false;
    let mut largest_gap = 0u64;
    // Power-of-two alignment can be checked on the union of all low bits.
    let mut alignment = 0u64;
    loop {
        cancel.check()?;
        line.clear();
        let len = lines.by_ref().take(16385).read_until(b'\n', &mut line)?;
        if len == 0 {
            break;
        }
        if len > 16384 || line.last() != Some(&b'\n') {
            return Err(invalid("oversized or unfinished manifest entry"));
        }
        let f: Finding = serde_json::from_slice(&line)?;
        let mut expected = name(f.offset, &f.extension, f.integrity, !f.fragments.is_empty())?;
        if f.filename.as_deref() != Some(&expected) {
            let Some(text) = f
                .filename
                .as_deref()
                .filter(|s| organize::check_name(s, &expected))
            else {
                return Err(invalid("inconsistent manifest filename"));
            };
            expected = text.to_owned();
            named = true;
        }
        if last.is_some_and(|o| f.offset <= o) || f.size == 0 {
            return Err(invalid("inconsistent manifest entry"));
        }
        first.get_or_insert(f.offset);
        let end = |offset: u64, size: u64| {
            offset
                .checked_add(size)
                .ok_or_else(|| invalid("manifest extent overflow"))
        };
        let physical_end = match f.fragments.as_slice() {
            [] => end(f.offset, f.size)?,
            runs if (2..=fragments::MAX_RUNS).contains(&runs.len())
                && runs[0].offset == f.offset
                && matches!(f.integrity, Integrity::Checksum | Integrity::Structural) =>
            {
                let mut size = 0;
                let mut max = 0;
                for (i, run) in runs.iter().enumerate() {
                    let stop = end(run.offset, run.size)?;
                    if run.size == 0
                        || run.offset < f.offset
                        || runs[..i]
                            .iter()
                            .any(|p| p.offset < stop && p.offset + p.size > run.offset)
                    {
                        return Err(invalid("invalid or overlapping fragment"));
                    }
                    if i > 0 {
                        let prev = &runs[i - 1];
                        let jump = run.offset.abs_diff(prev.offset + prev.size);
                        if jump == 0 {
                            return Err(invalid("adjacent fragments must be merged"));
                        }
                        alignment |= prev.size | jump;
                        largest_gap = largest_gap.max(jump);
                    }
                    size = end(size, run.size)?;
                    max = max.max(stop);
                }
                if size != f.size {
                    return Err(invalid("inconsistent fragment sizes"));
                }
                fragmented += 1;
                max
            }
            _ => return Err(invalid("inconsistent manifest fragments")),
        };
        max_end = max_end.max(physical_end);
        last = Some(f.offset);
        result.checked += 1;
        bytes = bytes
            .checked_add(f.size)
            .ok_or_else(|| invalid("invalid manifest sizes"))?;
        let path = dir.join(&expected);
        let correct = match fs::symlink_metadata(&path) {
            Ok(meta) => {
                seen += 1;
                if meta.is_file() && !is_link(&meta) && meta.len() == f.size {
                    let (hash, size) =
                        copy_reporting(regular(&path)?, io::sink(), |_| {}, Some(cancel))?;
                    size == f.size && f.sha256.as_deref() == Some(&hash)
                } else {
                    false
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => return Err(e),
        };
        if correct {
            visit(&f)?;
        } else {
            result.failed += 1;
            if result.examples.len() < 10 {
                result.examples.push(expected)
            }
        }
    }
    let mut actual = 0u64;
    for entry in fs::read_dir(dir)? {
        cancel.check()?;
        let filename = entry?.file_name();
        if filename == resume::NAME {
            resume::Header::verify(&dir.join(resume::NAME))?;
        } else if filename != "manifest.jsonl" && filename != "summary.json" {
            actual += 1
        }
    }
    result.extra = actual.saturating_sub(seen);
    let summary = match regular(&dir.join("summary.json")) {
        Ok(file) => {
            if file.metadata()?.len() > 16384 {
                return Err(invalid("oversized summary"));
            }
            let s: Stats = serde_json::from_reader(file.take(16384))?;
            result.completed = !s.cancelled
                && (!named || s.organized)
                && s.scanned == s.total
                && s.skipped_allocated
                    .checked_add(s.skipped_unselected)
                    .is_some_and(|n| n <= s.total)
                && s.files == result.checked
                && s.fragmented == fragmented
                && match s.fragment_block_size {
                    0 => fragmented == 0 && s.fragment_limited == 0 && s.fragment_ambiguous == 0,
                    block => {
                        fragments::valid_block(block)
                            && alignment.is_multiple_of(block)
                            && largest_gap <= fragments::MAX_GAP_BLOCKS * block
                    }
                }
                && s.bytes == bytes
                && s.files.checked_add(s.rejected) == Some(s.candidates)
                && s.in_flight_bytes == 0
                && first.is_none_or(|n| n >= s.range_offset)
                && s.range_offset
                    .checked_add(s.total)
                    .is_some_and(|end| max_end <= end);
            Some(s)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    Ok((result, summary))
}
