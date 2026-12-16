//! Parallel header discovery, followed by ordered validation and publication.
use crate::{output::Output, *};
use aho_corasick::AhoCorasick;
use rayon::prelude::*;
use std::{
    cmp::Reverse,
    fs::File,
    path::Path,
    time::{Duration, Instant},
};

const MAX_SCAN_MEMORY: usize = 256 << 20;
const MAX_HITS: usize = 65_536;
const ESTIMATE_LIMIT: u64 = 16 << 20;

struct Scanner {
    signatures: Vec<Signature>,
    matcher: AhoCorasick,
    overlap: usize,
}

#[derive(Default)]
struct Chunk {
    data: Vec<u8>,
    // (file start relative to this chunk, signature priority)
    hits: Vec<(usize, usize)>,
}

impl Scanner {
    fn new(mut signatures: Vec<Signature>, opts: &Options) -> io::Result<Self> {
        if !(1..=32).contains(&opts.threads) || opts.chunk_size == 0 || opts.max_file_size == 0 {
            return Err(invalid(
                "use 1..=32 threads and positive chunk and file sizes",
            ));
        }
        if signatures.is_empty() || signatures.iter().any(|s| s.magic.is_empty()) {
            return Err(invalid("no usable signatures selected"));
        }
        let overlap = signatures
            .iter()
            .map(|s| s.offset.saturating_add(s.magic.len() - 1))
            .max()
            .unwrap_or(0);
        if opts.chunk_size.saturating_add(overlap) > MAX_SCAN_MEMORY / opts.threads {
            return Err(invalid("scan buffers with overlap would exceed 256 MiB"));
        }
        // Long patterns disambiguate common prefixes. Preserve registration
        // order for ties and always try a parser before a signature estimate.
        signatures.sort_by_key(|s| (!s.structured, Reverse(s.magic.len())));
        let matcher =
            AhoCorasick::new(signatures.iter().map(|s| &s.magic)).map_err(io::Error::other)?;
        Ok(Self {
            signatures,
            matcher,
            overlap,
        })
    }

    fn search(&self, chunk: &mut Chunk, core: usize, cancel: &Cancel) -> io::Result<()> {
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
                chunk.hits.push((pos, id));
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
        mut consume: impl FnMut(u64, usize, &[(usize, usize)]) -> io::Result<()>,
    ) -> io::Result<()> {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(opts.threads)
            .build()
            .map_err(io::Error::other)?;
        let mut chunks = (0..opts.threads)
            .map(|_| Chunk::default())
            .collect::<Vec<_>>();
        let stride = opts.chunk_size as u64;
        let mut base = 0;
        while base < image.len() && !cancel.cancelled() {
            let remaining = image.len() - base;
            let count = remaining.div_ceil(stride).min(opts.threads as u64) as usize;
            let batch = &mut chunks[..count];
            pool.install(|| {
                batch.par_iter_mut().enumerate().try_for_each(|(i, chunk)| {
                    let pos = base + i as u64 * stride;
                    let available = image.len() - pos;
                    let size = available.min(stride + self.overlap as u64) as usize;
                    chunk.data.resize(size, 0);
                    image.read_at(pos, &mut chunk.data)?;
                    self.search(chunk, available.min(stride) as usize, cancel)
                })
            })?;
            for chunk in batch {
                if cancel.cancelled() {
                    break;
                }
                let core = chunk.data.len().min(opts.chunk_size);
                consume(opts.offset + base, core, &chunk.hits)?;
                base += core as u64;
            }
        }
        Ok(())
    }
}

// At most one undecided tail survives a chunk boundary. A partial or
// signature-only recovery ends before the next candidate and never hides it.
struct Pending {
    offset: u64,
    minimum: u64,
    extent: Extent,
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
    covered_until: u64,
    pending: Option<Pending>,
}

impl<F: FnMut(Event)> Recovery<'_, F> {
    fn progress(&mut self, force: bool) {
        if force || self.last_progress.elapsed() >= Duration::from_millis(200) {
            self.last_progress = Instant::now();
            self.stats.elapsed_ms = self.start.elapsed().as_millis() as u64;
            (self.event)(Event::Progress(self.stats.clone()));
        }
    }

    fn publish(&mut self, offset: u64, extent: Extent) -> io::Result<()> {
        if self.cancel.cancelled() {
            return Ok(());
        }
        if self.stats.files >= self.opts.max_files {
            return Err(invalid("max_files exceeded"));
        }
        if extent.size > self.opts.max_output_bytes - self.stats.bytes {
            return Err(invalid("max_output_bytes exceeded"));
        }
        let view = View::new(self.image, offset, extent.size, self.cancel)?;
        let finding = self.output.publish(&view, offset, &extent)?;
        if matches!(
            extent.integrity,
            Integrity::Checksum | Integrity::Structural
        ) {
            self.covered_until = self.covered_until.max(offset + extent.size);
        }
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
                self.publish(tail.offset, tail.extent)?;
            }
        }
        Ok(())
    }

    fn candidate(
        &mut self,
        offset: u64,
        hits: &[(usize, usize)],
        scanner: &Scanner,
    ) -> io::Result<()> {
        self.stats.candidates += 1;
        if !self.opts.embedded && offset < self.covered_until {
            self.stats.rejected += 1;
            return Ok(());
        }
        let limit = (self.end - offset).min(self.opts.max_file_size);
        let view = View::new(self.image, offset, limit, self.cancel)?;
        for (index, &(_, id)) in hits.iter().enumerate() {
            let sig = &scanner.signatures[id];
            let minimum = (sig.offset + sig.magic.len()) as u64;
            if minimum > limit
                || hits[..index].iter().any(|&(_, prev)| {
                    let other = &scanner.signatures[prev];
                    other.key == sig.key
                        && other.structured == sig.structured
                        && (other.offset + other.magic.len()) as u64 <= limit
                })
            {
                continue;
            }
            let integrity = if sig.structured {
                match formats::probe(&sig.key, &view) {
                    Ok(Some(extent)) if (minimum..=limit).contains(&extent.size) => {
                        self.pending = None;
                        return self.publish(offset, extent);
                    }
                    Ok(_) => continue,
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                        if !self.opts.partial {
                            continue;
                        }
                        Integrity::Partial
                    }
                    Err(e) => return Err(e),
                }
            } else {
                Integrity::Estimated
            };
            self.pending.get_or_insert_with(|| Pending {
                offset,
                minimum,
                extent: Extent {
                    size: if sig.structured {
                        limit
                    } else {
                        limit.min(ESTIMATE_LIMIT)
                    },
                    extension: sig.key.clone(),
                    integrity,
                },
            });
            if !sig.structured {
                break;
            }
        }
        if self.pending.is_none() {
            self.stats.rejected += 1;
        }
        Ok(())
    }

    fn consume(
        &mut self,
        start: u64,
        core: usize,
        hits: &[(usize, usize)],
        scanner: &Scanner,
    ) -> io::Result<()> {
        self.stats.scanned += core as u64;
        for group in hits.chunk_by(|a, b| a.0 == b.0) {
            if self.cancel.cancelled() {
                return Ok(());
            }
            let offset = start + group[0].0 as u64;
            self.flush_pending(offset)?;
            if self.cancel.cancelled() {
                return Ok(());
            }
            self.candidate(offset, group, scanner)?;
            self.progress(false);
        }
        let end = start + core as u64;
        if self
            .pending
            .as_ref()
            .is_some_and(|p| p.offset + p.extent.size <= end)
        {
            self.flush_pending(end)?;
        }
        self.progress(false);
        Ok(())
    }
}

/// Scan a byte range of a seekable image. Pass `None` for a dry run, or a
/// new directory for recovery. Events are delivered on the calling thread
/// in source order. Cancellation returns the totals committed so far.
pub fn run(
    image: &Path,
    output: Option<&Path>,
    opts: &Options,
    cancel: &Cancel,
    event: impl FnMut(Event),
) -> io::Result<Stats> {
    let start = Instant::now();
    let file = File::open(image)?;
    let size = file.metadata()?.len();
    let available = size
        .checked_sub(opts.offset)
        .ok_or_else(|| invalid("offset exceeds image size"))?;
    let total = opts.length.unwrap_or(available);
    if total > available {
        return Err(invalid("requested range exceeds image size"));
    }
    let selected = View::new(&file, opts.offset, total, cancel)?;
    let scanner = Scanner::new(catalog::signatures(opts)?, opts)?;
    let mut recovery = Recovery {
        image: &file,
        end: opts.offset + total,
        opts,
        cancel,
        output: Output::new(output, opts)?,
        event,
        stats: Stats {
            total,
            ..Stats::default()
        },
        start,
        last_progress: start,
        covered_until: 0,
        pending: None,
    };
    recovery.progress(true);
    let result = scanner.scan(&selected, opts, cancel, |start, core, hits| {
        recovery.consume(start, core, hits, &scanner)
    });
    if let Err(error) = result
        && !(cancel.cancelled()
            && error.kind() == io::ErrorKind::Other
            && error.to_string() == "cancelled")
    {
        return Err(error);
    }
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
        scanner.search(&mut chunk, 4, &Cancel::default())?;
        assert_eq!(chunk.hits, [(0, 0), (0, 1), (1, 0), (1, 1), (2, 1)]);
        chunk.data.resize(MAX_HITS, b'A');
        assert!(
            scanner
                .search(&mut chunk, MAX_HITS, &Cancel::default())
                .is_err()
        );
        assert_eq!(chunk.hits.len(), MAX_HITS);
        Ok(())
    }

    #[test]
    fn estimates_span_chunks_and_stop_on_cancellation() -> io::Result<()> {
        let mut image = tempfile::NamedTempFile::new()?;
        image.write_all(b"...BLENDER123BLENDER4567")?;
        let opts = Options {
            formats: vec!["blend".into()],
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
