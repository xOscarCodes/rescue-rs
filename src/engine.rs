//! Parallel header discovery, followed by ordered validation and publication.
use crate::{output::Output, *};
use aho_corasick::{AhoCorasick, AhoCorasickKind};
use rayon::prelude::*;
use std::{
    collections::BTreeMap,
    path::Path,
    sync::atomic::AtomicU64,
    time::{Duration, Instant},
};

const MAX_SCAN_MEMORY: usize = 256 << 20;
const MAX_HITS: usize = 65_536;
const ESTIMATE_LIMIT: u64 = 16 << 20;

struct Scanner {
    signatures: Vec<Signature>,
    matcher: AhoCorasick,
    prefixes: Option<Prefixes>,
    skip_zeros: bool,
    overlap: usize,
    aligned: Vec<Vec<usize>>,
    grid: Option<u64>,
}

// Relative offsets fit under the scan buffer cap. Aho-Corasick pattern
// identifiers are u32, so a full hit list requires only 512 KiB per worker.
type Hit = (u32, u32);

// For large catalogues most byte pairs cannot start any pattern. A
// 128 KiB table lets us check adjacent pairs independently, without a
// state transition per byte. Chain patterns sharing the same prefix.
struct Prefixes {
    first: Vec<u16>,
    next: Vec<u16>,
}

impl Prefixes {
    fn new(rules: &[Signature]) -> Option<Self> {
        if !(100..u16::MAX as usize).contains(&rules.len())
            || rules.iter().any(|s| s.magic.len() < 2)
        {
            return None;
        }
        let mut first = vec![u16::MAX; 65536];
        let mut next = Vec::with_capacity(rules.len());
        for (i, s) in rules.iter().enumerate() {
            let key = u16::from_le_bytes([s.magic[0], s.magic[1]]) as usize;
            next.push(first[key]);
            first[key] = i as u16;
        }
        Some(Self { first, next })
    }
}

#[derive(Default)]
struct Chunk {
    data: Vec<u8>,
    // (file start relative to this chunk, signature priority)
    hits: Vec<Hit>,
    error: Option<io::Error>,
}

// Reuse the bytes we already read to locate each hit. Keep this layer
// below View so even cached reads obey the probe budget and cancellation.
struct ChunkSource<'a> {
    image: &'a dyn ImageSource,
    start: u64,
    data: &'a [u8],
}

impl ImageSource for ChunkSource<'_> {
    fn read_chunk(&self, offset: u64, dest: &mut [u8]) -> io::Result<usize> {
        if let Some(pos) = offset.checked_sub(self.start)
            && pos < self.data.len() as u64
        {
            let bytes = &self.data[pos as usize..];
            let n = dest.len().min(bytes.len());
            dest[..n].copy_from_slice(&bytes[..n]);
            return Ok(n);
        }
        self.image.read_chunk(offset, dest)
    }
}

// Common single-byte patterns, blank sectors and weak filesystem signatures
// are only candidates at 512-byte boundaries relative to the selected range.
// Custom signatures always retain byte-granular matching.
fn block_only(s: &Signature) -> bool {
    s.structured
        && (s.magic.len() == 1
            || matches!(
                s.key.as_str(),
                "dovecot" | "ecryptfs" | "fat" | "ext2" | "xfs" | "dta" | "myi" | "tga"
            )
            || (s.key == "crw" && s.magic.len() == 2))
}

impl Scanner {
    fn configured(opts: &Options) -> io::Result<Arc<Self>> {
        use std::sync::OnceLock;
        // Reuse the automaton across disk images in long-running library and GUI sessions.
        static SCANNERS: [OnceLock<Arc<Scanner>>; 3] = [const { OnceLock::new() }; 3];
        // Compatibility adds an extra Ogg trigger. Never share that scanner
        // with ordinary extended recovery, even when the format filter is empty.
        let cache = &SCANNERS[if opts.photorec_compat {
            2
        } else {
            opts.extended as usize
        }];
        let standard = !opts.paranoid_no
            && opts.formats.is_empty()
            && opts.signature_file.is_none()
            && opts.alignment.is_none();
        if standard && let Some(scanner) = cache.get() {
            Self::validate_options(opts, scanner.overlap)?;
            return Ok(scanner.clone());
        }
        let scanner = Arc::new(Self::new(catalog::signatures(opts)?, opts)?);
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
        if opts
            .alignment
            .is_some_and(|n| !fragments::valid_block(u64::from(n)))
        {
            return Err(invalid(
                "alignment must be a power of two from 512 to 65536 bytes",
            ));
        }
        if opts.fragment_pass && (!opts.fragments || opts.alignment.is_none()) {
            return Err(invalid(
                "a direct fragment pass requires fragments and an aligned search",
            ));
        }
        if (opts.fragments || opts.mode_ext2) && !fragments::valid_block(opts.fragment_block_size) {
            return Err(invalid(
                "fragment block size must be a power of two from 512 to 65536",
            ));
        }
        if opts
            .tar_blocking_factor
            .is_some_and(|n| !(1..=65_536).contains(&n))
        {
            return Err(invalid("TAR blocking factor must be between 1 and 65536"));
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
        signatures.sort_by_key(|s| (block_only(s), catalog::priority(s)));
        let grid = opts.alignment.map(u64::from);
        let split = if grid.is_some() {
            0
        } else {
            signatures.partition_point(|s| !block_only(s))
        };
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
        // The default builder chooses an NFA for over 100 patterns. Use
        // a DFA when even one 256-entry u32 row per pattern byte fits
        // in 8 MiB. Long custom rules can otherwise inflate this to 64 MiB.
        let rules = &signatures[..split];
        let bytes = rules.iter().map(|s| s.magic.len()).sum::<usize>();
        let kind = if bytes <= 8192 {
            AhoCorasickKind::DFA
        } else {
            AhoCorasickKind::ContiguousNFA
        };
        let matcher = AhoCorasick::builder()
            .kind(Some(kind))
            .build(rules.iter().map(|s| &s.magic))
            .map_err(io::Error::other)?;
        let skip_zeros = rules.iter().all(|s| s.magic.iter().any(|&b| b != 0));
        Ok(Self {
            prefixes: Prefixes::new(rules),
            signatures,
            matcher,
            skip_zeros,
            aligned,
            grid,
            overlap,
        })
    }

    fn record(&self, hits: &mut Vec<Hit>, core: usize, start: usize, id: usize) -> io::Result<()> {
        // Ownership depends on the inferred file start, even if the
        // matching bytes lie entirely in the next worker's range.
        if let Some(pos) = start.checked_sub(self.signatures[id].offset)
            && pos < core
        {
            if hits.len() == MAX_HITS {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "too many signatures in one chunk, reduce chunk size or filter formats",
                ));
            }
            hits.push((pos as u32, id as u32));
        }
        Ok(())
    }

    fn search_bytes(&self, chunk: &mut Chunk, core: usize, cancel: &Cancel) -> io::Result<()> {
        let data = &chunk.data;
        // Include lookahead when checking whether a zero run is safe to skip.
        let (blocks, tail) = data.as_chunks::<64>();
        if self.skip_zeros && blocks.iter().all(|b| *b == [0; 64]) && tail.iter().all(|&b| b == 0) {
            return Ok(());
        }
        if let Some(table) = &self.prefixes {
            // Repetitive data can trigger a long chain at every byte.
            // Bound prefix checks by bytes compared and restart with
            // Aho-Corasick on those chunks, keeping search linear.
            let mut remaining = data.len() / 2;
            for (start, &pair) in data.array_windows::<2>().enumerate() {
                let mut id = table.first[u16::from_le_bytes(pair) as usize];
                while id != u16::MAX {
                    if cancel.cancelled() {
                        return Ok(());
                    }
                    let magic = &self.signatures[id as usize].magic;
                    let Some(left) = remaining.checked_sub(magic.len()) else {
                        chunk.hits.clear();
                        return self.search_automaton(chunk, core, cancel);
                    };
                    remaining = left;
                    if data[start..].starts_with(magic) {
                        self.record(&mut chunk.hits, core, start, id as usize)?;
                    }
                    id = table.next[id as usize];
                }
            }
            Ok(())
        } else {
            self.search_automaton(chunk, core, cancel)
        }
    }

    fn search_automaton(&self, chunk: &mut Chunk, core: usize, cancel: &Cancel) -> io::Result<()> {
        for m in self.matcher.find_overlapping_iter(&chunk.data) {
            if cancel.cancelled() {
                return Ok(());
            }
            self.record(&mut chunk.hits, core, m.start(), m.pattern().as_usize())?;
        }
        Ok(())
    }

    fn search(&self, chunk: &mut Chunk, core: usize, base: u64, cancel: &Cancel) -> io::Result<()> {
        chunk.hits.clear();
        if self.grid.is_none() {
            self.search_bytes(chunk, core, cancel)?;
        }
        if !self.aligned.is_empty() {
            let step = self.grid.unwrap_or(512);
            let first = ((step - base % step) % step) as usize;
            for pos in (first..core).step_by(step as usize) {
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
                    if block_only(sig) && !catalog::prefilter(&sig.key, prefix) {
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
        origin: u64,
        cancel: &Cancel,
        mut consume: impl FnMut(u64, usize, &Chunk) -> io::Result<()>,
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
                let aligned_pos = match self.grid {
                    Some(_) => opts.offset - origin + pos,
                    None => pos,
                };
                let available = image.len() - pos;
                let size = available.min(stride + self.overlap as u64) as usize;
                chunk.data.resize(size, 0);
                chunk.error = image
                    .read_at(pos, &mut chunk.data)
                    .and_then(|()| {
                        self.search(chunk, available.min(stride) as usize, aligned_pos, cancel)
                    })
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
                consume(opts.offset + base, core, chunk)?;
                base += core as u64;
            }
        }
        Ok(())
    }
}

// phbs.c samples ten starts. photorec.c:find_blocksize halves the
// candidate unit on each disagreement and updates its phase to that of
// the disagreeing header. Revisit earlier starts whenever the grid changes.
pub(crate) fn discover_grid(
    snapshot: &source::Snapshot,
    opts: &Options,
    sector: u64,
    cancel: &Cancel,
) -> io::Result<(u64, u64)> {
    let len = opts
        .length
        .ok_or_else(|| invalid("missing discovery length"))?;
    let range = View::new(&snapshot.file, opts.offset, len, cancel)?;
    let scanner = Scanner::configured(opts)?;
    let stride = opts.chunk_size.min(1 << 20) as u64;
    let mut chunk = Chunk::default();
    let mut pos = 0;
    let mut starts = Vec::with_capacity(10);
    'sample: while pos < len {
        cancel.check()?;
        let core = stride.min(len - pos);
        let size = (core + scanner.overlap as u64).min(len - pos);
        chunk.data.resize(size as usize, 0);
        range.read_at(pos, &mut chunk.data)?;
        scanner.search(&mut chunk, core as usize, pos, cancel)?;
        let source = ChunkSource {
            image: &snapshot.file,
            start: opts.offset + pos,
            data: &chunk.data,
        };
        for group in chunk.hits.chunk_by(|a, b| a.0 == b.0) {
            cancel.check()?;
            let at = pos + u64::from(group[0].0);
            let view = View::new(&source, opts.offset + at, (len - at).min(65536), cancel)?;
            for &(_, index) in group {
                let sig = &scanner.signatures[index as usize];
                // Reuse the short header checks without running the final
                // file decoder or creating recovery output during discovery.
                if compat::paranoid_no::discovery_handles(sig, opts.paranoid_no)
                    && compat::paranoid_no::probe(sig, &view, None)?.is_none()
                {
                    continue;
                }
                starts.push(at);
                if starts.len() == 10 {
                    break 'sample;
                }
                break;
            }
        }
        pos += core;
    }
    cancel.check()?;
    if starts.is_empty() {
        return Ok((sector, opts.offset));
    }
    let mut unit = 65536;
    let mut phase = 0;
    loop {
        let old = unit;
        for &at in &starts {
            if unit > sector && at % unit != phase {
                unit /= 2;
                phase = at % unit;
            }
        }
        if unit == old {
            return Ok((unit, opts.offset + phase));
        }
    }
}

enum EstimateReader {
    Native,
    Compatibility,
    PhotoRecBlocks {
        next_atom: u64,
        reset_previous: bool,
    },
}
struct Recheck {
    signature: Signature,
    original: u64,
    reader: EstimateReader,
}
struct Candidate {
    text: bool,
    offset: u64,
    minimum: u64,
    // Keep the original validator and size only for native estimates.
    recheck: Option<Recheck>,
    extent: Extent,
    runs: Vec<Fragment>,
}

// Only retain future runs. Hits arrive in ascending order even when
// a fragmented file maps its later runs in reverse order. A file in
// any gap remains eligible for recovery.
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

    fn insert(&mut self, offset: u64, size: u64, runs: &[Fragment]) {
        self.until = self
            .until
            .max(offset + runs.first().map_or(size, |r| r.size));
        for run in runs.iter().skip(1) {
            // Earlier runs were scanned before this header was discovered.
            if run.offset < offset {
                continue;
            }
            let stop = run.offset + run.size;
            let next = self.future.entry(run.offset).or_insert(stop);
            *next = (*next).max(stop);
        }
        self.advance(offset);
    }
}

struct Recovery<'a, F> {
    image: &'a dyn ImageSource,
    // Bounds of this individual free or selected extent, not the whole volume.
    range_start: u64,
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

    fn publish(&mut self, offset: u64, extent: Extent, runs: Vec<Fragment>) -> io::Result<()> {
        if self.cancel.cancelled() {
            return Ok(());
        }
        if self.stats.files >= self.opts.max_files {
            return Err(invalid("max_files exceeded"));
        }
        if extent.size > self.opts.max_output_bytes - self.stats.bytes {
            return Err(invalid("max_output_bytes exceeded"));
        }
        let view = if runs.is_empty() {
            View::new(self.image, offset, extent.size, self.cancel)?
        } else {
            View::new(
                self.image,
                self.range_start,
                self.end - self.range_start,
                self.cancel,
            )?
            .mapped(runs)?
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
            self.covered.insert(offset, extent.size, &finding.fragments);
        }
        self.stats.fragmented += u64::from(!view.runs().is_empty());
        self.stats.files += 1;
        self.stats.bytes += extent.size;
        (self.event)(Event::Found(finding));
        Ok(())
    }

    // Report whether this header terminated a file at that exact byte.
    fn flush_pending(&mut self, end: u64) -> io::Result<bool> {
        if let Some(mut tail) = self.pending.take() {
            tail.extent.size = tail.extent.size.min(end - tail.offset);
            // A competing start, the extent cap or a future fragment can
            // cut away fields that justified this estimate. Repeat the same
            // checks on the shorter view, under the original read budget.
            if tail.extent.size >= tail.minimum
                && let Some(check) = &tail.recheck
                && (tail.extent.size < check.original
                    || matches!(check.reader, EstimateReader::PhotoRecBlocks { .. }))
            {
                let view = View::new(self.image, tail.offset, tail.extent.size, self.cancel)?
                    .with_probe_budget(&self.probe_bytes_left);
                let sig = &check.signature;
                let result = match check.reader {
                    EstimateReader::Native => catalog::probe(sig, &view),
                    EstimateReader::Compatibility => compat::probe(sig, &view),
                    // Only now is the next accepted header known. Streaming
                    // checks must not reject a file based on later blocks.
                    EstimateReader::PhotoRecBlocks { reset_previous, .. } => {
                        compat::paranoid_no::probe(
                            sig,
                            &view,
                            Some(compat::paranoid_no::Grid {
                                block: self.opts.alignment.unwrap_or(512),
                                reset_previous,
                            }),
                        )
                    }
                };
                tail.extent.size = match result {
                    Ok(Some(mut e)) if e.size <= view.len() => {
                        if self.opts.photorec_compat {
                            catalog::upstream_suffix(sig, &mut e.extension);
                        }
                        if e.extension == tail.extent.extension {
                            e.size
                        } else {
                            0
                        }
                    }
                    Ok(_) => 0,
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => 0,
                    Err(e) => return Err(e),
                };
            }
            if tail.extent.size < tail.minimum {
                self.stats.rejected += 1;
            } else {
                let adjacent = tail.extent.size == end - tail.offset;
                self.publish(tail.offset, tail.extent, Vec::new())?;
                return Ok(adjacent);
            }
        }
        Ok(false)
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
        source: &ChunkSource<'_>,
    ) -> io::Result<Option<Candidate>> {
        self.covered.advance(offset);
        if offset < self.covered.until {
            return Ok(None);
        }
        let mut fallback = None;
        let limit = (self.end - offset).min(self.opts.max_file_size);
        let view = View::new(source, offset, limit, self.cancel)?
            .with_probe_budget(&self.probe_bytes_left);
        // file_mov.c suppresses aligned atom headers only at the exact
        // end of the preceding atom. Keep a cursor to avoid rescanning.
        let mov_continuation = if self.opts.paranoid_no
            && let Some(tail) = self.pending.as_mut()
            && let Some(check) = &mut tail.recheck
            && let EstimateReader::PhotoRecBlocks { next_atom, .. } = &mut check.reader
            && check.signature.key == "mp4"
            && tail.extent.extension != "jp2"
            && hits.iter().any(|&(_, id)| {
                let s = &scanner.signatures[id as usize];
                s.structured && s.key == "mp4" && s.magic != b"ftyp"
            }) {
            let prefix = View::new(source, tail.offset, offset - tail.offset, self.cancel)?
                .with_probe_budget(&self.probe_bytes_left);
            compat::paranoid_no::mov_continuation(&prefix, next_atom)?
        } else {
            false
        };
        // PhotoRec normally skips the data sector after a TAR header.
        // psearchn.c clears that previous block when the TAR header
        // itself finished another file, losing that first suppression.
        let pending = self.pending.as_ref().and_then(|p| {
            p.recheck
                .as_ref()
                .filter(|c| !matches!(c.reader, EstimateReader::Native))
                .map(|c| (p.offset, c.signature.key.as_str(), &c.reader))
        });
        if !self.opts.embedded
            && let Some((start, "tar", reader)) = pending
            && offset - start >= 512
            && !(offset - start == 512
                && matches!(
                    reader,
                    EstimateReader::PhotoRecBlocks {
                        reset_previous: true,
                        ..
                    }
                ))
        {
            let mut header = [0; 512];
            View::new(source, offset - 512, 512, self.cancel)?
                .with_probe_budget(&self.probe_bytes_left)
                .read_at(0, &mut header)?;
            if compat::tar_header(&header) {
                return Ok(None);
            }
        }
        for (index, &(_, id)) in hits.iter().enumerate() {
            let sig = &scanner.signatures[id as usize];
            if sig.structured
                && let Some((_, family, _)) = pending
                && family == sig.key
            {
                if family == "tar" && !self.opts.embedded {
                    continue;
                }
                if mov_continuation && sig.magic != b"ftyp" {
                    continue;
                }
                if family == "ogg" && limit >= 6 {
                    let mut flags = [0];
                    view.read_at(5, &mut flags)?;
                    if flags[0] & 2 == 0 {
                        continue;
                    }
                }
            }
            let text = matches!(sig.key.as_str(), "txt" | "fasttxt" | "snz") && sig.structured;
            if text && self.pending.as_ref().is_some_and(|c| c.text) {
                continue;
            }
            // An estimated Dovecot file shortened at a competing header
            // must still contain the nonzero bytes after the zero prefix.
            let minimum = if sig.structured && sig.key == "dovecot" {
                remain::DOVECOT as u64 + 2
            } else {
                (sig.offset + sig.magic.len()) as u64
            };
            if minimum > limit
                || hits[..index].iter().any(|&(_, prev)| {
                    let other = &scanner.signatures[prev as usize];
                    other.key == sig.key
                        && !variants::handles(other)
                        && !variants::handles(sig)
                        && other.structured == sig.structured
                        && (other.offset + other.magic.len()) as u64 <= limit
                })
            {
                continue;
            }
            let integrity = if sig.structured {
                // Keep validated fragment searches independent of PhotoRec's
                // contiguous block estimates, including indirect block mode.
                let may_join = (self.opts.fragments || self.opts.mode_ext2)
                    && !variants::handles(sig)
                    && fragments::eligible(&sig.key, false);
                let blocks =
                    self.opts.paranoid_no && !may_join && compat::paranoid_no::handles(sig);
                let result = if blocks {
                    compat::paranoid_no::probe(sig, &view, None)
                } else {
                    catalog::probe(sig, &view)
                };
                let (mut extent, truncated) = match result {
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => (None, true),
                    Err(e) => return Err(e),
                    Ok(v) => (v.filter(|e| (minimum..=limit).contains(&e.size)), false),
                };
                let mut runs = Vec::new();
                let fragment_search = may_join && fragments::eligible(&sig.key, extent.is_some());
                if fragment_search {
                    let physical = View::new(
                        source,
                        self.range_start,
                        self.end - self.range_start,
                        self.cancel,
                    )?;
                    match fragments::search(
                        &sig.key,
                        &physical,
                        offset - self.range_start,
                        self.opts,
                        &mut self.fragment_budget,
                    )? {
                        fragments::Outcome::Joined(e, g) => {
                            extent = Some(e);
                            runs = g;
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
                if self.opts.photorec_compat
                    && !blocks
                    && sig.key == "fasttxt"
                    && extent
                        .as_ref()
                        .is_some_and(|hit| hit.integrity == Integrity::Estimated && hit.size < 10)
                {
                    // data_check_txt drops runs that stop in the first ten bytes.
                    extent = None;
                }
                let compatibility_reader =
                    self.opts.photorec_compat && extent.is_none() && !fragment_search && !blocks;
                if compatibility_reader {
                    extent = match compat::probe(sig, &view) {
                        Ok(e) => e.filter(|e| (minimum..=limit).contains(&e.size)),
                        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => None,
                        Err(e) => return Err(e),
                    };
                }
                if let Some(mut extent) = extent {
                    if self.opts.photorec_compat {
                        catalog::upstream_suffix(sig, &mut extent.extension);
                    }
                    if extent.integrity == Integrity::Estimated {
                        if !(self.opts.extended || self.opts.photorec_compat || blocks) {
                            continue;
                        }
                        // Some registered signatures contain a shorter signature
                        // for the same family at their end (IIXPR3 and XPR3).
                        // Its start is inside the accepted header. Do not cut
                        // the longer match in half or lose its true offset.
                        if let Some(tail) = &self.pending
                            && let Some(outer) = tail.recheck.as_ref().map(|r| &r.signature)
                            && outer.key == sig.key
                            && outer.magic.len() > sig.magic.len()
                            && outer.magic.ends_with(&sig.magic)
                            && tail.offset + (outer.offset + outer.magic.len()) as u64
                                == offset + minimum
                        {
                            continue;
                        }
                        let original = extent.size;
                        extent.size = extent.size.min(ESTIMATE_LIMIT);
                        if let Some((&boundary, _)) = self.covered.future.first_key_value() {
                            extent.size = extent.size.min(boundary - offset);
                        }
                        fallback.get_or_insert(Candidate {
                            text,
                            offset,
                            minimum,
                            recheck: Some(Recheck {
                                signature: sig.clone(),
                                original,
                                reader: if blocks {
                                    EstimateReader::PhotoRecBlocks {
                                        next_atom: 0,
                                        reset_previous: false,
                                    }
                                } else if compatibility_reader {
                                    EstimateReader::Compatibility
                                } else {
                                    EstimateReader::Native
                                },
                            }),
                            extent,
                            runs: Vec::new(),
                        });
                        continue;
                    }
                    if extent.extension == "tar"
                        && runs.is_empty()
                        && extent.integrity == Integrity::Structural
                        && let Some(factor) = self.opts.tar_blocking_factor
                    {
                        extent.size = formats::tar_record(&view, extent.size, factor)?;
                    }
                    return Ok(Some(Candidate {
                        text,
                        offset,
                        minimum,
                        recheck: None,
                        extent,
                        runs,
                    }));
                }
                if blocks || !truncated || !self.opts.partial {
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
                recheck: None,
                runs: Vec::new(),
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

    fn scan_range(
        &mut self,
        scanner: &Scanner,
        image: &View<'_>,
        opts: &Options,
        origin: u64,
    ) -> io::Result<()> {
        if !opts.fragment_pass {
            return scanner.scan(image, opts, origin, self.cancel, |start, core, chunk| {
                self.consume(start, core, chunk, scanner)
            });
        }

        // phbf.c starts at remembered search-space boundaries. Once a file
        // has been removed the next whole block becomes a possible start.
        // Do not turn a missing header into a new whole-volume search.
        let block = opts.fragment_block_size;
        let mut chunk = Chunk::default();
        let mut pos = 0;
        while pos < image.len() && !self.cancel.cancelled() {
            let size = (image.len() - pos).min(1 + scanner.overlap as u64);
            chunk.data.resize(size as usize, 0);
            image.read_at(pos, &mut chunk.data)?;
            scanner.search(&mut chunk, 1, 0, self.cancel)?;
            let (bytes, joined) = (self.stats.bytes, self.stats.fragmented);
            self.consume(opts.offset + pos, 1, &chunk, scanner)?;
            self.flush_pending(self.end)?;
            pos += 1;
            if self.cancel.cancelled() {
                return Ok(());
            }
            let saved = self.stats.bytes - bytes;
            if saved == 0 || self.stats.fragmented != joined {
                break;
            }
            let advance = saved
                .checked_next_multiple_of(block)
                .unwrap_or(u64::MAX)
                .saturating_sub(1)
                .min(image.len() - pos);
            self.stats.scanned += advance;
            pos += advance;
        }
        if !self.cancel.cancelled() {
            self.stats.scanned += image.len() - pos;
        }
        Ok(())
    }

    fn consume(
        &mut self,
        start: u64,
        core: usize,
        chunk: &Chunk,
        scanner: &Scanner,
    ) -> io::Result<()> {
        self.stats.scanned += core as u64;
        let source = ChunkSource {
            image: self.image,
            start,
            data: &chunk.data,
        };
        for group in chunk.hits.chunk_by(|a, b| a.0 == b.0) {
            if self.cancel.cancelled() {
                return Ok(());
            }
            let offset = start + group[0].0 as u64;
            self.flush_capped(offset)?;
            if self.cancel.cancelled() {
                return Ok(());
            }
            let mut candidate = self.probe(offset, group, scanner, &source)?;
            if let Some(c) = &mut candidate {
                if self.flush_pending(offset)?
                    && let Some(check) = &mut c.recheck
                    && let EstimateReader::PhotoRecBlocks { reset_previous, .. } = &mut check.reader
                {
                    *reset_previous = true;
                }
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
                        self.publish(offset, c.extent, c.runs)?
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
    run_targeted(image, output, opts, &[], &[], cancel, event)
}

/// As with [run], but restrict carving to the union of ext block groups
/// selected by group number or inode. Leave both lists empty when using
/// PhotoRec selections in `opts`. Free-space mode intersects groups with free runs.
pub fn run_targeted(
    image: &Path,
    output: Option<&Path>,
    opts: &Options,
    groups: &[u64],
    inodes: &[u64],
    cancel: &Cancel,
    event: impl FnMut(Event),
) -> io::Result<Stats> {
    recover(
        source::Snapshot::open(image)?,
        output,
        None,
        opts,
        Selection::Ext(groups, inodes),
        cancel,
        event,
    )
}

/// Continue an incomplete recovery into a **new** directory. The previous
/// directory must be private and stable. Replay discovery and probes to
/// reconstruct coverage, deferred endings and budgets. Compare all previously
/// committed rows and file bytes during publication. Events and quotas include
/// the replayed files. See docs/resume.md for compatible options.
#[allow(clippy::too_many_arguments)]
pub fn resume_targeted(
    image: &Path,
    previous: &Path,
    output: &Path,
    opts: &Options,
    groups: &[u64],
    inodes: &[u64],
    cancel: &Cancel,
    event: impl FnMut(Event),
) -> io::Result<Stats> {
    recover(
        source::Snapshot::open(image)?,
        Some(output),
        Some(previous),
        opts,
        Selection::Ext(groups, inodes),
        cancel,
        event,
    )
}

pub(crate) enum Selection<'a> {
    Ext(&'a [u64], &'a [u64]),
    /// Validated absolute, ordered, non-overlapping ranges from sessionp.c.
    PhotoRec(Vec<Fragment>),
}

pub(crate) fn recover(
    snapshot: source::Snapshot,
    output: Option<&Path>,
    previous: Option<&Path>,
    opts: &Options,
    selection: Selection<'_>,
    cancel: &Cancel,
    event: impl FnMut(Event),
) -> io::Result<Stats> {
    let start = Instant::now();
    let size = snapshot.size;
    let available = size
        .checked_sub(opts.offset)
        .ok_or_else(|| invalid("offset exceeds image size"))?;
    let total = opts.length.unwrap_or(available);
    if total > available {
        return Err(invalid("requested range exceeds image size"));
    }
    let end = opts.offset + total;
    if let Some(scope) = &opts.scope {
        scope.check(&snapshot, opts.offset, end, opts.unallocated)?;
        if (matches!(selection, Selection::Ext(groups, inodes) if !groups.is_empty() || !inodes.is_empty())
            || opts.ext_selection.is_some())
            && opts.offset != scope.offset
        {
            return Err(invalid(
                "ext targets must use the start of the selected volume",
            ));
        }
    }
    let (groups, inodes, session) = match selection {
        Selection::Ext(groups, inodes) => (groups, inodes, None),
        Selection::PhotoRec(ranges) => {
            if ranges.is_empty() || opts.ext_selection.is_some() || previous.is_some() {
                return Err(invalid("invalid PhotoRec session selection"));
            }
            (&[][..], &[][..], Some(ranges))
        }
    };
    if let Some(sector) = opts.unformat_sector {
        if previous.is_some()
            || !groups.is_empty()
            || !inodes.is_empty()
            || opts.ext_selection.is_some()
            || opts.fragment_pass
        {
            return Err(invalid(
                "FAT unformat cannot be combined with a previous recovery, ext targets or a fragment pass",
            ));
        }
        return fatvol::unformat::run_in(
            snapshot,
            output,
            opts,
            sector,
            session.as_deref(),
            cancel,
            event,
        );
    }
    // Script bounds describe a partition that must contain the full volume.
    // Native --length is a scan window and may intentionally cut a group short.
    let (groups, inodes, volume_length) = if let Some(selection) = &opts.ext_selection {
        if !groups.is_empty() || !inodes.is_empty() {
            return Err(invalid("cannot combine PhotoRec and native ext selections"));
        }
        if opts.length.is_none() || opts.alignment.is_none() {
            return Err(invalid(
                "resolve the PhotoRec ext selection before scanning",
            ));
        }
        let (groups, inodes) = selection.targets();
        (groups, inodes, opts.length)
    } else {
        let bounded = opts
            .scope
            .as_ref()
            .filter(|_| !groups.is_empty() || !inodes.is_empty())
            .map(|scope| scope.size);
        (groups, inodes, bounded)
    };
    let imported = session.is_some();
    let targets = if let Some(ranges) = session {
        ranges
    } else if volume_length.is_none() && groups.is_empty() && inodes.is_empty() {
        Vec::new()
    } else {
        ext::target_ranges_in(
            &snapshot,
            opts.offset,
            volume_length,
            groups,
            inodes,
            cancel,
        )?
        .into_iter()
        .map(|r| Fragment {
            offset: r.offset,
            size: r.length,
        })
        .collect()
    };
    let scanner = Scanner::configured(opts)?;
    let output = Output::for_run(output, previous, opts, cancel, |model| {
        let header = resume::Header::new(
            &snapshot,
            total,
            opts,
            groups,
            inodes,
            &scanner.signatures,
            model,
        )?;
        Ok(if imported {
            header.with_session(&targets)
        } else {
            header
        })
    })?;
    // Limit allocation metadata reads to the selected partition as well.
    let (snapshot, budget) = if imported {
        (
            snapshot.within(opts.offset, total)?,
            targets.iter().map(|r| r.size).sum(),
        )
    } else if let Some(scope) = &opts.scope {
        (snapshot.within(scope.offset, scope.size)?, total)
    } else {
        (snapshot, total)
    };
    let file = &snapshot.file;
    let selected = View::new(file, opts.offset, total, cancel)?;
    let mut recovery = Recovery {
        image: file,
        range_start: opts.offset,
        end: opts.offset + total,
        opts,
        cancel,
        output,
        event,
        stats: Stats {
            range_offset: opts.offset,
            fragment_block_size: if opts.fragments || opts.mode_ext2 {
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
        fragment_budget: fragments::run_budget(budget),
        probe_bytes_left: AtomicU64::new(budget.saturating_mul(16).saturating_add(64 << 20)),
        pending: None,
    };
    recovery.progress(true);
    let result = if opts.unallocated || !targets.is_empty() {
        // Account separately for the two filters, including partially completed runs.
        let mut remaining = targets.iter().peekable();
        let mut excluded = 0u64;
        let mut sub = opts.clone();
        let mut scan_run = |at: u64, len: u64| {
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
            if targets.is_empty() {
                recovery.stats.skipped_allocated += at - cursor;
            } else {
                while let Some(range) = remaining.peek() {
                    if range.offset + range.size > at {
                        break;
                    }
                    excluded += range.size;
                    remaining.next();
                }
                let seen = excluded + remaining.peek().map_or(0, |r| at.saturating_sub(r.offset));
                let skipped = at - opts.offset - seen;
                recovery.stats.skipped_allocated +=
                    at - cursor - (skipped - recovery.stats.skipped_unselected);
                recovery.stats.skipped_unselected = skipped;
            }
            recovery.stats.scanned = at - opts.offset;
            let len = len.min(end - at);
            sub.offset = at;
            recovery.range_start = at;
            recovery.end = at + len;
            let run = View::new(file, at, len, cancel)?;
            // PhotoRec jumps to the first byte of each remaining run (pnext.h).
            // Native free runs and ext selections retain the partition's grid.
            let origin = if imported { at } else { opts.offset };
            recovery.scan_range(&scanner, &run, &sub, origin)?;
            if cancel.cancelled() {
                return Err(io::Error::other("cancelled"));
            }
            recovery.flush_pending(recovery.end)?;
            recovery.progress(false);
            Ok(())
        };
        let result = if !opts.unallocated {
            targets.iter().try_for_each(|r| scan_run(r.offset, r.size))
        } else {
            filesystem::free_ranges_in(&snapshot, opts.offset, cancel, |at, len| {
                if targets.is_empty() {
                    return scan_run(at, len);
                }
                let stop = at.saturating_add(len).min(end);
                let first = targets.partition_point(|r| r.offset + r.size <= at);
                for r in targets[first..].iter().take_while(|r| r.offset < stop) {
                    let start = at.max(r.offset);
                    scan_run(start, stop.min(r.offset + r.size) - start)?;
                }
                Ok(())
            })
        };
        if result.is_ok() && !cancel.cancelled() {
            let skipped = total - recovery.stats.scanned
                + recovery.stats.skipped_allocated
                + recovery.stats.skipped_unselected;
            if !targets.is_empty() {
                let included: u64 = targets
                    .iter()
                    .map(|r| r.size.min(end.saturating_sub(r.offset)))
                    .sum();
                recovery.stats.skipped_unselected = total - included;
            }
            recovery.stats.skipped_allocated = skipped - recovery.stats.skipped_unselected;
            recovery.stats.scanned = total;
        }
        result
    } else {
        recovery.scan_range(&scanner, &selected, opts, opts.offset)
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
    fn cached_probes_charge_for_reads_and_continue_past_lookahead() -> io::Result<()> {
        struct Suffix;
        impl ImageSource for Suffix {
            fn read_chunk(&self, offset: u64, dest: &mut [u8]) -> io::Result<usize> {
                assert_eq!((offset, dest.len()), (104, 2));
                dest.copy_from_slice(b"EF");
                Ok(2)
            }
        }
        let source = ChunkSource {
            image: &Suffix,
            start: 100,
            data: b"ABCD",
        };
        let cancel = Cancel::default();
        let budget = AtomicU64::new(7);
        let view = View::new(&source, 101, 5, &cancel)?.with_probe_budget(&budget);
        let mut buf = [0; 5];
        view.read_at(0, &mut buf[..2])?;
        assert_eq!(&buf[..2], b"BC");
        view.read_at(0, &mut buf)?;
        assert_eq!(&buf, b"BCDEF");
        assert!(view.read_at(0, &mut buf[..1]).is_err());
        Ok(())
    }

    #[test]
    fn zero_windows_preserve_aligned_rules_custom_zeros_and_lookahead() -> io::Result<()> {
        let opts = Options::default();
        let cancel = Cancel::default();
        let aligned = Signature {
            structured: true,
            ..signature(0, &[0])
        };
        let scanner = Scanner::new(vec![aligned, signature(0, b"\0x")], &opts)?;
        let mut chunk = Chunk {
            data: vec![0; 65],
            ..Chunk::default()
        };
        scanner.search(&mut chunk, 64, 0, &cancel)?;
        assert_eq!(chunk.hits, [(0, 1)]);
        chunk.data[64] = b'x';
        scanner.search(&mut chunk, 64, 0, &cancel)?;
        assert_eq!(chunk.hits, [(0, 1), (63, 0)]);
        let scanner = Scanner::new(vec![signature(0, b"\0\0")], &opts)?;
        chunk.data.truncate(3);
        scanner.search(&mut chunk, 3, 0, &cancel)?;
        assert_eq!(chunk.hits, [(0, 0), (1, 0)]);
        Ok(())
    }

    #[test]
    fn large_rule_sets_use_compact_tables() -> io::Result<()> {
        let opts = Options::default();
        let default = Scanner::configured(&opts)?;
        assert_eq!(default.matcher.kind(), AhoCorasickKind::DFA);
        let rules = (1..=3).map(|b| signature(0, &[b; 4095])).collect();
        let scanner = Scanner::new(rules, &opts)?;
        assert_eq!(scanner.matcher.kind(), AhoCorasickKind::ContiguousNFA);
        let mut chunk = Chunk {
            data: vec![2; 4096],
            ..Chunk::default()
        };
        scanner.search(&mut chunk, 4096, 0, &Cancel::default())?;
        assert_eq!(chunk.hits, [(0, 1), (1, 1)]);
        Ok(())
    }

    #[test]
    fn prefix_search_and_dense_fallback_match_the_automaton() -> io::Result<()> {
        let opts = Options::default();
        let cancel = Cancel::default();
        let mut rules = vec![
            signature(0, b"AB"),
            signature(2, b"AB"),
            signature(0, b"ABA"),
        ];
        rules.extend((0..100).map(|b| signature(0, &[b'A', b'B', b])));
        let mut scanner = Scanner::new(rules.clone(), &opts)?;
        let mut reference = Scanner::new(rules.clone(), &opts)?;
        reference.prefixes = None;
        assert!(scanner.prefixes.is_some());

        // The sparse input fits the prefix budget, with signatures
        // overlapping and starting beyond the end of the core. The dense
        // input forces a restart after matches have already been recorded.
        let mut sparse = vec![b'X'; 8192];
        sparse[..5].copy_from_slice(b"ABABA");
        sparse[8190..].copy_from_slice(b"AB");
        for data in [sparse, b"AB".repeat(4096)] {
            let mut chunk = Chunk {
                data,
                ..Chunk::default()
            };
            scanner.search(&mut chunk, 8190, 0, &cancel)?;
            let hits = std::mem::take(&mut chunk.hits);
            reference.search(&mut chunk, 8190, 0, &cancel)?;
            assert!(!hits.is_empty());
            assert_eq!(hits, chunk.hits);
        }
        rules.push(signature(0, b"A"));
        scanner = Scanner::new(rules, &opts)?;
        assert!(scanner.prefixes.is_none());
        Ok(())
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
                scanner.scan(&view, &opts, opts.offset, &cancel, |base, _, chunk| {
                    starts.extend(chunk.hits.iter().map(|(pos, _)| base + *pos as u64));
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
