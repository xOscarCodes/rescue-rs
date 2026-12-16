//! Parallel header discovery, followed by ordered validation and publication.
use crate::{output::Output, *};
use aho_corasick::AhoCorasick;
use rayon::prelude::*;
use std::{
    cmp::Reverse,
    collections::BTreeMap,
    fs::File,
    path::Path,
    sync::atomic::AtomicU64,
    time::{Duration, Instant},
};

const MAX_SCAN_MEMORY: usize = 256 << 20;
const MAX_HITS: usize = 65_536;
const ESTIMATE_LIMIT: u64 = 16 << 20;

#[derive(Clone)]
struct Scanner {
    signatures: Vec<Signature>,
    matcher: AhoCorasick,
    overlap: usize,
    aligned: Vec<Vec<usize>>,
}

// Relative offsets fit under the scan buffer cap. Aho-Corasick pattern
// identifiers are u32, so a full hit list requires only 512 KiB per worker.
type Hit = (u32, u32);

#[derive(Default)]
struct Chunk {
    data: Vec<u8>,
    // (file start relative to this chunk, signature priority)
    hits: Vec<Hit>,
    error: Option<io::Error>,
}

// Common single-byte patterns, blank sectors and weak filesystem signatures
// are only candidates at 512-byte boundaries relative to the selected range.
// Custom signatures always retain byte-granular matching.
fn block_only(s: &Signature) -> bool {
    s.structured
        && (s.magic.len() == 1
            || matches!(
                s.key.as_str(),
                "dovecot" | "ecryptfs" | "fat" | "ext2" | "xfs" | "dta" | "myi"
            )
            || (s.key == "crw" && s.magic.len() == 2))
}

impl Scanner {
    fn configured(opts: &Options) -> io::Result<Self> {
        use std::sync::OnceLock;
        // Reuse the automaton across disk images in long-running library and GUI sessions.
        static SCANNERS: [OnceLock<Scanner>; 2] = [OnceLock::new(), OnceLock::new()];
        let cache = &SCANNERS[opts.extended as usize];
        let standard = opts.formats.is_empty() && opts.signature_file.is_none();
        if standard && let Some(scanner) = cache.get() {
            Self::validate_options(opts, scanner.overlap)?;
            return Ok(scanner.clone());
        }
        let scanner = Self::new(catalog::signatures(opts)?, opts)?;
        if standard {
            let _ = cache.set(scanner.clone());
        }
        Ok(scanner)
    }

    fn validate_options(opts: &Options, overlap: usize) -> io::Result<()> {
        if !(1..=32).contains(&opts.threads) || opts.chunk_size == 0 || opts.max_file_size == 0 {
            return Err(invalid(
                "use 1..=32 threads and positive chunk and file sizes",
            ));
        }
        if opts.fragments && !fragments::valid_block(opts.fragment_block_size) {
            return Err(invalid(
                "fragment block size must be a power of two from 512 to 65536",
            ));
        }
        if opts.chunk_size.saturating_add(overlap) > MAX_SCAN_MEMORY / opts.threads {
            return Err(invalid("scan buffers with overlap would exceed 256 MiB"));
        }
        Ok(())
    }
    fn new(mut signatures: Vec<Signature>, opts: &Options) -> io::Result<Self> {
        if signatures.is_empty() || signatures.iter().any(|s| s.magic.is_empty()) {
            return Err(invalid("no usable signatures selected"));
        }
        let overlap = signatures
            .iter()
            .map(|s| {
                s.offset
                    .saturating_add(s.magic.len() - 1)
                    .max(if block_only(s) { 511 } else { 0 })
            })
            .max()
            .unwrap_or(0);
        Self::validate_options(opts, overlap)?;
        // Long patterns disambiguate common prefixes. Preserve registration
        // order for ties and always try a parser before a signature estimate.
        signatures.sort_by_key(|s| (block_only(s), !s.structured, Reverse(s.magic.len())));
        let split = signatures.partition_point(|s| !block_only(s));
        let mut aligned = Vec::new();
        if split != signatures.len() {
            aligned.resize_with(257, Vec::new);
            for (i, s) in signatures.iter().enumerate().skip(split) {
                aligned[if s.offset == 0 {
                    s.magic[0] as usize
                } else {
                    256
                }]
                .push(i);
            }
        }
        let matcher = AhoCorasick::new(signatures[..split].iter().map(|s| &s.magic))
            .map_err(io::Error::other)?;
        Ok(Self {
            signatures,
            matcher,
            aligned,
            overlap,
        })
    }

    fn search(&self, chunk: &mut Chunk, core: usize, base: u64, cancel: &Cancel) -> io::Result<()> {
        chunk.hits.clear();
        for m in self.matcher.find_overlapping_iter(&chunk.data) {
            if cancel.cancelled() {
                return Ok(());
            }
            let id = m.pattern().as_usize();
            // Ownership depends on the inferred file start, even if the
            // matching bytes lie entirely in the next worker's range.
            if let Some(pos) = m.start().checked_sub(self.signatures[id].offset)
                && pos < core
            {
                if chunk.hits.len() == MAX_HITS {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "too many signatures in one chunk, reduce chunk size or filter formats",
                    ));
                }
                chunk.hits.push((pos as u32, m.pattern().as_u32()));
            }
        }
        if !self.aligned.is_empty() {
            let first = ((512 - base % 512) % 512) as usize;
            for pos in (first..core).step_by(512) {
                if cancel.cancelled() {
                    return Ok(());
                }
                let prefix = &chunk.data[pos..];
                for &id in self.aligned[prefix[0] as usize]
                    .iter()
                    .chain(&self.aligned[256])
                {
                    let sig = &self.signatures[id];
                    if prefix
                        .get(sig.offset..)
                        .is_none_or(|data| !data.starts_with(&sig.magic))
                    {
                        continue;
                    }
                    if !catalog::prefilter(&sig.key, prefix) {
                        continue;
                    }
                    if chunk.hits.len() == MAX_HITS {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "too many aligned signatures, reduce chunk size or filter formats",
                        ));
                    }
                    chunk.hits.push((pos as u32, id as u32));
                }
            }
        }
        chunk.hits.sort_unstable();
        Ok(())
    }

    fn scan(
        &self,
        image: &View<'_>,
        opts: &Options,
        cancel: &Cancel,
        mut consume: impl FnMut(u64, usize, &[Hit]) -> io::Result<()>,
    ) -> io::Result<()> {
        let stride = opts.chunk_size as u64;
        let workers = image.len().div_ceil(stride).min(opts.threads as u64) as usize;
        let pool = (workers > 1)
            .then(|| rayon::ThreadPoolBuilder::new().num_threads(workers).build())
            .transpose()
            .map_err(io::Error::other)?;
        let mut chunks = (0..workers).map(|_| Chunk::default()).collect::<Vec<_>>();
        let mut base = 0;
        while base < image.len() && !cancel.cancelled() {
            let remaining = image.len() - base;
            let count = remaining.div_ceil(stride).min(opts.threads as u64) as usize;
            let batch = &mut chunks[..count];
            // Store errors alongside the corresponding data. A later worker
            // failing must never discard an earlier chunk or mask its error.
            let load = |(i, chunk): (usize, &mut Chunk)| {
                let pos = base + i as u64 * stride;
                let available = image.len() - pos;
                let size = available.min(stride + self.overlap as u64) as usize;
                chunk.data.resize(size, 0);
                chunk.error = image
                    .read_at(pos, &mut chunk.data)
                    .and_then(|()| self.search(chunk, available.min(stride) as usize, pos, cancel))
                    .err();
            };
            if let Some(pool) = &pool {
                pool.install(|| batch.par_iter_mut().enumerate().for_each(load));
            } else {
                load((0, &mut batch[0]));
            }
            for chunk in batch {
                if cancel.cancelled() {
                    break;
                }
                if let Some(error) = chunk.error.take() {
                    return Err(error);
                }
                let core = chunk.data.len().min(opts.chunk_size);
                consume(opts.offset + base, core, &chunk.hits)?;
                base += core as u64;
            }
        }
        Ok(())
    }
}

struct Candidate {
    text: bool,
    offset: u64,
    minimum: u64,
    extent: Extent,
    gap: Option<fragments::Gap>,
}

// Only retain future runs. Hits arrive in ascending order and forward
// gaps are bounded. A file in the gap remains eligible for recovery.
#[derive(Default)]
struct Coverage {
    until: u64,
    future: BTreeMap<u64, u64>,
}
impl Coverage {
    fn advance(&mut self, pos: u64) {
        while let Some((&start, &end)) = self.future.first_key_value() {
            if start > pos.max(self.until) {
                break;
            }
            self.until = self.until.max(end);
            self.future.pop_first();
        }
    }

    fn insert(&mut self, offset: u64, size: u64, gap: Option<fragments::Gap>) {
        if let Some(g) = gap {
            self.until = self.until.max(offset + g.split);
            let stop = offset + g.skip + size;
            let next = self.future.entry(offset + g.split + g.skip).or_insert(stop);
            *next = (*next).max(stop);
        } else {
            self.until = self.until.max(offset + size);
        }
        self.advance(offset);
    }
}

struct Recovery<'a, F> {
    image: &'a File,
    end: u64,
    opts: &'a Options,
    cancel: &'a Cancel,
    output: Output,
    event: F,
    stats: Stats,
    start: Instant,
    last_progress: Instant,
    covered: Coverage,
    fragment_budget: u64,
    probe_bytes_left: AtomicU64,
    // A partial or estimated tail waits for the next accepted start or its cap.
    pending: Option<Candidate>,
}

impl<F: FnMut(Event)> Recovery<'_, F> {
    fn progress(&mut self, force: bool) {
        if force || self.last_progress.elapsed() >= Duration::from_millis(200) {
            self.last_progress = Instant::now();
            self.stats.elapsed_ms = self.start.elapsed().as_millis() as u64;
            (self.event)(Event::Progress(self.stats.clone()));
        }
    }

    fn publish(
        &mut self,
        offset: u64,
        extent: Extent,
        gap: Option<fragments::Gap>,
    ) -> io::Result<()> {
        if self.cancel.cancelled() {
            return Ok(());
        }
        if self.stats.files >= self.opts.max_files {
            return Err(invalid("max_files exceeded"));
        }
        if extent.size > self.opts.max_output_bytes - self.stats.bytes {
            return Err(invalid("max_output_bytes exceeded"));
        }
        let view = match gap {
            None => View::new(self.image, offset, extent.size, self.cancel)?,
            Some(g) => View::new(self.image, offset, self.end - offset, self.cancel)?
                .skipping(g, extent.size)?,
        };
        let finding = self.output.publish(&view, offset, &extent, |done| {
            if self.last_progress.elapsed() >= Duration::from_millis(200) {
                self.last_progress = Instant::now();
                let mut snapshot = self.stats.clone();
                snapshot.elapsed_ms = self.start.elapsed().as_millis() as u64;
                snapshot.in_flight_bytes = done;
                (self.event)(Event::Progress(snapshot));
            }
        })?;
        if !self.opts.embedded
            && matches!(
                extent.integrity,
                Integrity::Checksum | Integrity::Structural
            )
        {
            self.covered.insert(offset, extent.size, gap);
        }
        self.stats.fragmented += u64::from(gap.is_some());
        self.stats.files += 1;
        self.stats.bytes += extent.size;
        (self.event)(Event::Found(finding));
        Ok(())
    }

    fn flush_pending(&mut self, end: u64) -> io::Result<()> {
        if let Some(mut tail) = self.pending.take() {
            tail.extent.size = tail.extent.size.min(end - tail.offset);
            if tail.extent.size < tail.minimum {
                self.stats.rejected += 1;
            } else {
                self.publish(tail.offset, tail.extent, None)?;
            }
        }
        Ok(())
    }

    fn flush_capped(&mut self, end: u64) -> io::Result<()> {
        if self
            .pending
            .as_ref()
            .is_some_and(|p| p.offset + p.extent.size <= end)
        {
            self.flush_pending(end)?;
        }
        Ok(())
    }

    fn probe(
        &mut self,
        offset: u64,
        hits: &[Hit],
        scanner: &Scanner,
    ) -> io::Result<Option<Candidate>> {
        self.covered.advance(offset);
        if offset < self.covered.until {
            return Ok(None);
        }
        let mut fallback = None;
        let limit = (self.end - offset).min(self.opts.max_file_size);
        let view = View::new(self.image, offset, limit, self.cancel)?
            .with_probe_budget(&self.probe_bytes_left);
        for (index, &(_, id)) in hits.iter().enumerate() {
            let sig = &scanner.signatures[id as usize];
            let text = matches!(sig.key.as_str(), "txt" | "fasttxt" | "snz") && sig.structured;
            if text && self.pending.as_ref().is_some_and(|c| c.text) {
                continue;
            }
            let minimum = (sig.offset + sig.magic.len()) as u64;
            if minimum > limit
                || hits[..index].iter().any(|&(_, prev)| {
                    let other = &scanner.signatures[prev as usize];
                    other.key == sig.key
                        && other.structured == sig.structured
                        && (other.offset + other.magic.len()) as u64 <= limit
                })
            {
                continue;
            }
            let integrity = if sig.structured {
                let (mut extent, truncated) = match catalog::probe(sig, &view) {
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => (None, true),
                    Err(e) => return Err(e),
                    Ok(v) => (v.filter(|e| (minimum..=limit).contains(&e.size)), false),
                };
                let mut gap = None;
                if self.opts.fragments && fragments::eligible(&sig.key, extent.is_some()) {
                    let physical = View::new(self.image, offset, self.end - offset, self.cancel)?;
                    match fragments::search(
                        &sig.key,
                        &physical,
                        self.opts,
                        &mut self.fragment_budget,
                    )? {
                        fragments::Outcome::Joined(e, g) => {
                            extent = Some(e);
                            gap = Some(g);
                        }
                        fragments::Outcome::Keep => {}
                        fragments::Outcome::Reject => extent = None,
                        fragments::Outcome::Ambiguous => {
                            self.stats.fragment_ambiguous += 1;
                            extent = None;
                        }
                        fragments::Outcome::Limited { keep_original } => {
                            self.stats.fragment_limited += 1;
                            if !keep_original {
                                extent = None;
                            }
                        }
                    }
                }
                if let Some(mut extent) = extent {
                    if extent.integrity == Integrity::Estimated {
                        if !self.opts.extended {
                            continue;
                        }
                        extent.size = extent.size.min(ESTIMATE_LIMIT);
                        if let Some((&boundary, _)) = self.covered.future.first_key_value() {
                            extent.size = extent.size.min(boundary - offset);
                        }
                        fallback.get_or_insert(Candidate {
                            text,
                            offset,
                            minimum,
                            extent,
                            gap: None,
                        });
                        continue;
                    }
                    return Ok(Some(Candidate {
                        text,
                        offset,
                        minimum,
                        extent,
                        gap,
                    }));
                }
                if !truncated || !self.opts.partial {
                    continue;
                }
                Integrity::Partial
            } else {
                Integrity::Estimated
            };
            fallback.get_or_insert_with(|| Candidate {
                text,
                offset,
                minimum,
                gap: None,
                extent: Extent {
                    size: self
                        .covered
                        .future
                        .first_key_value()
                        .map_or(limit, |(&p, _)| p - offset)
                        .min(limit)
                        .min(if sig.structured {
                            u64::MAX
                        } else {
                            ESTIMATE_LIMIT
                        }),
                    extension: sig.key.clone(),
                    integrity,
                },
            });
            if !sig.structured {
                break;
            }
        }
        Ok(fallback)
    }

    fn consume(
        &mut self,
        start: u64,
        core: usize,
        hits: &[Hit],
        scanner: &Scanner,
    ) -> io::Result<()> {
        self.stats.scanned += core as u64;
        for group in hits.chunk_by(|a, b| a.0 == b.0) {
            if self.cancel.cancelled() {
                return Ok(());
            }
            let offset = start + group[0].0 as u64;
            self.flush_capped(offset)?;
            if self.cancel.cancelled() {
                return Ok(());
            }
            let candidate = self.probe(offset, group, scanner)?;
            if candidate.is_some() {
                self.flush_pending(offset)?;
                if self.cancel.cancelled() {
                    return Ok(());
                }
            }
            self.stats.candidates += 1;
            match candidate {
                None => self.stats.rejected += 1,
                Some(c) => match c.extent.integrity {
                    Integrity::Partial | Integrity::Estimated => self.pending = Some(c),
                    Integrity::Checksum | Integrity::Structural => {
                        self.publish(offset, c.extent, c.gap)?
                    }
                },
            }
            self.progress(false);
        }
        self.flush_capped(start + core as u64)?;
        self.progress(false);
        Ok(())
    }
}

/// Scan a byte range of a seekable image. Pass `None` for a dry run, or a
/// new directory for recovery. Events are delivered on the calling thread
/// in source order. Progress updates occur between chunks and candidates,
/// so long probes and copies can delay an update. Cancellation returns the
/// totals committed so far. Cumulative format reads are limited to 16 times
/// the selected image length plus 64 MiB. Optional fragment search has
/// its own work budget. Output copies are separate.
pub fn run(
    image: &Path,
    output: Option<&Path>,
    opts: &Options,
    cancel: &Cancel,
    event: impl FnMut(Event),
) -> io::Result<Stats> {
    let start = Instant::now();
    let snapshot = source::Snapshot::open(image)?;
    let file = &snapshot.file;
    let size = file.metadata()?.len();
    let available = size
        .checked_sub(opts.offset)
        .ok_or_else(|| invalid("offset exceeds image size"))?;
    let total = opts.length.unwrap_or(available);
    if total > available {
        return Err(invalid("requested range exceeds image size"));
    }
    let selected = View::new(file, opts.offset, total, cancel)?;
    let scanner = Scanner::configured(opts)?;
    let mut recovery = Recovery {
        image: file,
        end: opts.offset + total,
        opts,
        cancel,
        output: Output::new(output, opts)?,
        event,
        stats: Stats {
            range_offset: opts.offset,
            fragment_block_size: if opts.fragments {
                opts.fragment_block_size
            } else {
                0
            },
            total,
            ..Stats::default()
        },
        start,
        last_progress: start,
        covered: Coverage::default(),
        fragment_budget: fragments::run_budget(total),
        probe_bytes_left: AtomicU64::new(total.saturating_mul(16).saturating_add(64 << 20)),
        pending: None,
    };
    recovery.progress(true);
    let result = if opts.unallocated {
        let end = opts.offset + total;
        let mut sub = opts.clone();
        let result = filesystem::free_ranges_in(&snapshot, opts.offset, cancel, |at, len| {
            if cancel.cancelled() {
                return Err(io::Error::other("cancelled"));
            }
            if at >= end {
                return Ok(());
            }
            let cursor = opts.offset + recovery.stats.scanned;
            if at < cursor {
                return Err(invalid("overlapping allocation runs"));
            }
            recovery.stats.skipped_allocated += at - cursor;
            recovery.stats.scanned = at - opts.offset;
            let len = len.min(end - at);
            sub.offset = at;
            recovery.end = at + len;
            let run = View::new(file, at, len, cancel)?;
            scanner.scan(&run, &sub, cancel, |start, core, hits| {
                recovery.consume(start, core, hits, &scanner)
            })?;
            if cancel.cancelled() {
                return Err(io::Error::other("cancelled"));
            }
            recovery.flush_pending(recovery.end)?;
            recovery.progress(false);
            Ok(())
        });
        if result.is_ok() && !cancel.cancelled() {
            recovery.stats.skipped_allocated += total - recovery.stats.scanned;
            recovery.stats.scanned = total;
        }
        result
    } else {
        scanner.scan(&selected, opts, cancel, |start, core, hits| {
            recovery.consume(start, core, hits, &scanner)
        })
    };
    if let Err(error) = result
        && !(cancel.cancelled()
            && error.kind() == io::ErrorKind::Other
            && error.to_string() == "cancelled")
    {
        return Err(error);
    }
    snapshot.check()?;
    recovery.stats.cancelled = cancel.cancelled();
    recovery.progress(true);
    recovery.output.finish(&recovery.stats)?;
    Ok(recovery.stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn signature(offset: usize, magic: &[u8]) -> Signature {
        Signature {
            offset,
            magic: magic.to_vec(),
            key: "abc".into(),
            structured: false,
        }
    }

    #[test]
    fn every_chunk_split_has_one_owner() -> io::Result<()> {
        let mut image = tempfile::tempfile()?;
        image.write_all(b"xx..ABC..ABC..ABC")?;
        let cancel = Cancel::default();
        let view = View::new(&image, 2, 14, &cancel)?;
        for threads in [1, 4] {
            for chunk_size in 1..=14 {
                let opts = Options {
                    offset: 2,
                    threads,
                    chunk_size,
                    ..Options::default()
                };
                let scanner = Scanner::new(vec![signature(2, b"ABC")], &opts)?;
                let mut starts = vec![];
                scanner.scan(&view, &opts, &cancel, |base, _, hits| {
                    starts.extend(hits.iter().map(|(pos, _)| base + *pos as u64));
                    Ok(())
                })?;
                assert_eq!(starts, [2, 7]);
            }
        }
        Ok(())
    }

    #[test]
    fn overlapping_headers_are_ordered_and_bounded() -> io::Result<()> {
        let scanner = Scanner::new(
            vec![signature(0, b"AA"), signature(0, b"AAA")],
            &Options::default(),
        )?;
        let mut chunk = Chunk {
            data: b"AAAA".to_vec(),
            ..Chunk::default()
        };
        scanner.search(&mut chunk, 4, 0, &Cancel::default())?;
        assert_eq!(chunk.hits, [(0, 0), (0, 1), (1, 0), (1, 1), (2, 1)]);
        chunk.data.resize(MAX_HITS, b'A');
        assert!(
            scanner
                .search(&mut chunk, MAX_HITS, 0, &Cancel::default())
                .is_err()
        );
        assert_eq!(chunk.hits.len(), MAX_HITS);
        Ok(())
    }

    #[test]
    fn estimates_span_chunks_and_stop_on_cancellation() -> io::Result<()> {
        let mut image = tempfile::NamedTempFile::new()?;
        image.write_all(b"...8BCB\x00\x01\x0b1238BCB\x00\x01\x0b4567")?;
        let opts = Options {
            formats: vec!["acb".into()],
            extended: true,
            threads: 3,
            chunk_size: 2,
            ..Options::default()
        };
        let mut found = vec![];
        let stats = run(image.path(), None, &opts, &Cancel::default(), |event| {
            if let Event::Found(f) = event {
                assert!(f.filename.is_none());
                assert_eq!(f.integrity, Integrity::Estimated);
                found.push((f.offset, f.size));
            }
        })?;
        assert_eq!(found, [(3, 10), (13, 11)]);
        assert_eq!((stats.bytes, stats.scanned), (21, 24));

        let cancel = Cancel::default();
        let stats = run(image.path(), None, &opts, &cancel, |event| {
            if matches!(event, Event::Found(_)) {
                cancel.cancel();
            }
        })?;
        assert!(stats.cancelled);
        assert_eq!((stats.bytes, stats.files), (10, 1));
        Ok(())
    }

    #[test]
    fn dense_second_chunk_keeps_the_same_committed_prefix() -> io::Result<()> {
        let mut image = tempfile::NamedTempFile::new()?;
        let dense = b"8BCB\x00\x01\x0b".repeat(MAX_HITS + 1);
        image.write_all(b"8BCB\x00\x01\x0b")?;
        image.as_file().set_len(dense.len() as u64)?;
        std::io::Seek::seek(&mut image, io::SeekFrom::End(0))?;
        image.write_all(&dense)?;
        let mut manifests = Vec::new();
        let tmp = tempfile::tempdir()?;
        for threads in [1, 2] {
            let dest = tmp.path().join(threads.to_string());
            let opts = Options {
                threads,
                chunk_size: dense.len(),
                formats: vec!["acb".into()],
                extended: true,
                max_file_size: 7,
                ..Options::default()
            };
            let err =
                run(image.path(), Some(&dest), &opts, &Cancel::default(), |_| {}).unwrap_err();
            assert!(err.to_string().contains("too many signatures"));
            let manifest = std::fs::read(dest.join("manifest.jsonl"))?;
            let only: Finding = serde_json::from_slice(&manifest)?;
            assert_eq!((only.offset, only.size), (0, 7));
            assert_eq!(
                std::fs::read(dest.join(only.filename.unwrap()))?,
                b"8BCB\x00\x01\x0b"
            );
            assert!(!dest.join("summary.json").exists());
            manifests.push(manifest);
        }
        assert_eq!(manifests[0], manifests[1]);
        Ok(())
    }

    #[test]
    fn repeated_probes_share_one_budget_but_scans_and_copies_are_free() -> io::Result<()> {
        let image = tempfile::tempfile()?;
        image.set_len(16)?;
        let cancel = Cancel::default();
        let bytes = AtomicU64::new(10);
        let probe = View::new(&image, 0, 16, &cancel)?.with_probe_budget(&bytes);
        probe.read_at(0, &mut [0; 4])?;
        use std::io::Read;
        probe.clone().read_exact(&mut [0; 4])?;
        let next = View::new(&image, 4, 12, &cancel)?.with_probe_budget(&bytes);
        let err = next.read_at(0, &mut [0; 3]).unwrap_err();
        assert!(err.to_string().contains("probe read budget exceeded"));
        next.read_at(0, &mut [0; 2])?;
        assert!(probe.read_at(0, &mut [0; 1]).is_err());
        View::new(&image, 0, 16, &cancel)?.read_at(0, &mut [0; 16])?;
        Ok(())
    }

    #[test]
    fn reject_impossible_windows_before_allocation() {
        for (threads, chunk_size) in [
            (0, 1),
            (33, 1),
            (1, 0),
            (2, MAX_SCAN_MEMORY / 2),
            (1, usize::MAX),
        ] {
            let opts = Options {
                threads,
                chunk_size,
                ..Options::default()
            };
            assert!(Scanner::new(vec![signature(1, b"XX")], &opts).is_err());
        }
    }
}
