//! A previous directory is read-only evidence. Its state never determines
//! which image bytes to recover, which offsets to skip or which paths to open.
use crate::*;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata},
    io::{BufRead, BufReader, Read},
    path::Path,
};

pub(crate) const NAME: &str = "resume.json";

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Header {
    version: u32,
    source: String,
    strategy: String,
    offset: u64,
    length: u64,
}

impl Header {
    pub fn new(
        snapshot: &source::Snapshot,
        total: u64,
        opts: &Options,
        groups: &[u64],
        inodes: &[u64],
        signatures: &[Signature],
        model: Option<&ai::Model>,
    ) -> io::Result<Self> {
        // Fingerprint what was actually loaded. In particular, do not reopen
        // paths for custom signatures or the model after reading their contents.
        let mut strategy = Sha256::new();
        serde_json::to_writer(
            &mut strategy,
            &(
                env!("CARGO_PKG_VERSION"),
                opts.max_file_size,
                opts.embedded,
                opts.partial,
                opts.extended,
                opts.unallocated,
                opts.alignment,
                opts.fragments.then_some(opts.fragment_block_size),
                groups,
                inodes,
                model,
            ),
        )?;
        // Preserve fingerprints of conventional scans from earlier builds.
        if opts.photorec_compat {
            serde_json::to_writer(&mut strategy, &"photorec_compat")?;
        }
        if let Some(scope) = &opts.scope {
            serde_json::to_writer(&mut strategy, &("scope", scope.offset, scope.size))?;
        }
        if let Some(blocks) = opts.tar_blocking_factor {
            serde_json::to_writer(&mut strategy, &("tar_blocking_factor", blocks))?;
        }
        if opts.fragment_pass {
            serde_json::to_writer(&mut strategy, &"fragment_pass")?;
        }
        if opts.mode_ext2 {
            serde_json::to_writer(&mut strategy, &("mode_ext2", opts.fragment_block_size))?;
        }
        if opts.paranoid_no {
            serde_json::to_writer(&mut strategy, &"paranoid_no")?;
        }
        for sig in signatures {
            serde_json::to_writer(
                &mut strategy,
                &(&sig.key, sig.offset, &sig.magic, sig.structured),
            )?;
        }
        Ok(Self {
            version: 1,
            source: snapshot.identity()?,
            strategy: format!("{:x}", strategy.finalize()),
            offset: opts.offset,
            length: total,
        })
    }

    /// A session's sparse scan must never match an unrestricted native replay.
    pub fn with_session(mut self, ranges: &[Fragment]) -> Self {
        let mut strategy = Sha256::new();
        strategy.update(b"photorec.ses");
        strategy.update(self.strategy.as_bytes());
        for range in ranges {
            strategy.update(range.offset.to_le_bytes());
            strategy.update(range.size.to_le_bytes());
        }
        self.strategy = format!("{:x}", strategy.finalize());
        self
    }

    pub fn write(&self, dir: &Path) -> io::Result<File> {
        // A live run cannot be mistaken for an interrupted run.
        let mut file = File::create_new(dir.join(NAME))?;
        file.try_lock().map_err(io::Error::from)?;
        serde_json::to_writer(&mut file, self)?;
        file.sync_all()?;
        Ok(file)
    }

    fn read(file: &File) -> io::Result<Self> {
        if file.metadata()?.len() > 1024 {
            return Err(invalid("oversized recovery descriptor"));
        }
        let header: Self = serde_json::from_reader(file.take(1024))?;
        for digest in [&header.source, &header.strategy] {
            if digest.len() != 64 || !digest.bytes().all(|c| c.is_ascii_hexdigit()) {
                return Err(invalid("invalid recovery fingerprint"));
            }
        }
        if header.version != 1 || header.offset.checked_add(header.length).is_none() {
            return Err(invalid("unsupported recovery descriptor"));
        }
        Ok(header)
    }

    /// Organized copies and older runs have no descriptor. If one exists,
    /// also match source metadata for regions without any recovered files.
    pub fn check_source(dir: &Path, image: &source::Snapshot, stats: &Stats) -> io::Result<()> {
        let file = match regular(&dir.join(NAME)) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        let header = Self::read(&file)?;
        if header.source != image.identity()?
            || header.offset != stats.range_offset
            || header.length != stats.total
        {
            return Err(invalid("image or range differs from the recorded recovery"));
        }
        Ok(())
    }

    pub fn verify(path: &Path) -> io::Result<()> {
        Self::read(&regular(path)?)?;
        Ok(())
    }
}

fn direct(path: &Path) -> io::Result<Metadata> {
    let meta = path.symlink_metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(invalid("unexpected reparse point in recovery"));
        }
    }
    Ok(meta)
}

fn regular(path: &Path) -> io::Result<File> {
    let meta = direct(path)?;
    if !meta.is_file() {
        return Err(invalid("expected a regular recovery file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err(invalid("unexpected hard link in recovery"));
        }
    }
    File::open(path)
}

pub(crate) struct Previous {
    _guard: File,
    dir: PathBuf,
    manifest: BufReader<File>,
    remaining: u64,
    bytes: u64,
    fragmented: u64,
    summary: Option<Stats>,
}

impl Previous {
    pub fn open(
        previous: &Path,
        destination: &Path,
        header: &Header,
        cancel: &Cancel,
    ) -> io::Result<Self> {
        let dir: PathBuf = previous.components().collect();
        if !direct(&dir)?.is_dir() {
            return Err(invalid("expected a previous recovery directory"));
        }
        let dir = dir.canonicalize()?;
        let parent = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        if parent.canonicalize()?.starts_with(&dir) {
            return Err(invalid("new output would modify the previous recovery"));
        }
        let guard = regular(&dir.join(NAME))?;
        guard.try_lock_shared().map_err(io::Error::from)?;
        if &Header::read(&guard)? != header {
            return Err(invalid("previous source or recovery settings differ"));
        }
        let manifest = BufReader::new(regular(&dir.join("manifest.jsonl"))?);
        let mut remaining = 0;
        let mut summary = None;
        for entry in fs::read_dir(&dir)? {
            cancel.check()?;
            let entry = entry?;
            match entry.file_name().to_str() {
                Some(NAME | "manifest.jsonl") => (),
                Some("summary.json") => {
                    let file = regular(&entry.path())?;
                    if file.metadata()?.len() > 16384 {
                        return Err(invalid("oversized previous summary"));
                    }
                    let stats: Stats = serde_json::from_reader(file.take(16384))?;
                    if !stats.cancelled {
                        return Err(invalid("previous recovery already completed"));
                    }
                    summary = Some(stats);
                }
                _ if entry.file_type()?.is_file() => remaining += 1,
                _ => return Err(invalid("unexpected previous recovery entry")),
            }
        }
        if let Some(stats) = &summary {
            // At cancellation there can be one uncommitted candidate, either
            // an estimate waiting for its boundary or an interrupted copy.
            let pending = stats
                .candidates
                .checked_sub(stats.rejected)
                .and_then(|accepted| accepted.checked_sub(stats.files));
            if stats.files != remaining
                || stats.range_offset != header.offset
                || stats.total != header.length
                || stats.scanned > stats.total
                || stats.in_flight_bytes != 0
                || !matches!(pending, Some(0 | 1))
                || stats
                    .skipped_allocated
                    .checked_add(stats.skipped_unselected)
                    .is_none_or(|skipped| skipped > stats.scanned)
            {
                return Err(invalid("inconsistent previous summary"));
            }
        }
        let mut result = Self {
            _guard: guard,
            dir,
            manifest,
            remaining,
            summary,
            bytes: 0,
            fragmented: 0,
        };
        if remaining == 0 {
            result.check_end()?;
        }
        Ok(result)
    }

    pub fn file(&self, generated_name: &str, size: u64) -> io::Result<Option<File>> {
        if self.remaining == 0 {
            return Ok(None);
        }
        let file = regular(&self.dir.join(generated_name))?;
        if file.metadata()?.len() != size {
            return Err(invalid("previous recovery file size differs"));
        }
        Ok(Some(file))
    }

    /// Compare against a bounded row regenerated by the engine. Never parse
    /// potentially untrusted filenames or use offsets supplied by the manifest.
    pub fn check_row(&mut self, line: &[u8], finding: &Finding) -> io::Result<()> {
        if self.remaining == 0 {
            return Ok(());
        }
        let mut saved = vec![0; line.len()];
        self.manifest.read_exact(&mut saved).map_err(|e| {
            if e.kind() == io::ErrorKind::UnexpectedEof {
                invalid("unfinished previous manifest entry")
            } else {
                e
            }
        })?;
        if saved != line {
            return Err(invalid("previous manifest differs from replayed recovery"));
        }
        self.remaining -= 1;
        self.bytes += finding.size;
        self.fragmented += u64::from(!finding.fragments.is_empty());
        if self.remaining == 0 {
            self.check_end()?;
        }
        Ok(())
    }

    pub fn check_end(&mut self) -> io::Result<()> {
        if self.remaining != 0
            || !self.manifest.fill_buf()?.is_empty()
            || self
                .summary
                .as_ref()
                .is_some_and(|s| (s.bytes, s.fragmented) != (self.bytes, self.fragmented))
        {
            return Err(invalid(
                "inconsistent or incomplete previous recovery prefix",
            ));
        }
        Ok(())
    }
}

/// Stream a previous file into a private temporary file only as its bytes
/// match the open image. The caller computes the usual SHA-256 in this pass.
pub(crate) struct Compared<R> {
    pub saved: File,
    pub image: R,
    pub buffer: Vec<u8>,
}

impl<R: Read> Read for Compared<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.saved.read(buf)?;
        self.buffer.resize(n, 0);
        self.image.read_exact(&mut self.buffer)?;
        if buf[..n] != self.buffer {
            return Err(invalid("previous recovery file differs from the image"));
        }
        Ok(n)
    }
}
