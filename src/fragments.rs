//! Bounded multi-run carving. Every hypothesis reads the original image through a
//! logical View. Only fully validated, unique mappings reach the copy path.
use crate::{
    Extent, Fragment, Options, View, extra,
    source::{BudgetExceeded, charge},
};
use std::{
    io,
    sync::atomic::{AtomicU64, Ordering},
};

mod archives;
mod chain;
mod jpeg;
mod pages;

pub(crate) const MAX_RUNS: usize = 128;
pub(crate) const MAX_GAP_BLOCKS: u64 = 64;
const CANDIDATE_WORK: u64 = 128 << 20;

pub(crate) fn valid_block(n: u64) -> bool {
    (512..=65536).contains(&n) && n.is_power_of_two()
}

pub(crate) fn run_budget(total: u64) -> u64 {
    total.saturating_mul(32).saturating_add(CANDIDATE_WORK)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Gap {
    pub split: u64,
    pub skip: i64,
}

pub(crate) enum Outcome {
    Keep,
    Reject,
    /// Offsets are relative to the current search extent until publication.
    Joined(Extent, Vec<Fragment>),
    Ambiguous,
    Limited {
        keep_original: bool,
    },
}

pub(crate) fn eligible(key: &str, complete: bool) -> bool {
    // A marker walk can accept sectors inserted into JPEG entropy data.
    key == "jpg" || (!complete && matches!(key, "png" | "gz" | "zip" | "ogg"))
}

struct Search<'a> {
    key: &'a str,
    // Physical offsets are relative to the whole selected extent. The
    // contiguous probe still sees byte zero at the signature.
    source: View<'a>,
    header: u64,
    image: View<'a>,
    max: u64,
    block: u64,
    budget: &'a AtomicU64,
    found: Option<(Extent, Vec<Fragment>)>,
    ambiguous: bool,
    keep_original: bool,
}

fn read<const N: usize>(v: &View<'_>, pos: u64) -> io::Result<[u8; N]> {
    let mut b = [0; N];
    v.read_at(pos, &mut b)?;
    Ok(b)
}

// Only logical end-of-view is evidence against a hypothesis. Source
// errors (including a shortened image) must terminate the recovery.
fn optional<T>(result: io::Result<Option<T>>) -> io::Result<Option<T>> {
    match result {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
        r => r,
    }
}

fn limited<T>() -> io::Result<T> {
    Err(io::Error::other(BudgetExceeded))
}

impl<'a> Search<'a> {
    fn new(
        key: &'a str,
        source: &View<'a>,
        header: u64,
        block: u64,
        max: u64,
        budget: &'a AtomicU64,
    ) -> io::Result<Self> {
        let source = source.clone().with_probe_budget(budget);
        Ok(Self {
            key,
            image: source.suffix(header)?,
            source,
            header,
            budget,
            block,
            max,
            found: None,
            ambiguous: false,
            keep_original: true,
        })
    }
    fn spend(&self, cost: u64) -> io::Result<()> {
        if self.image.cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        charge(self.budget, cost)
    }

    fn skips(&self, split: u64) -> impl Iterator<Item = u64> + use<> {
        let limit = (self.image.len().saturating_sub(split + 1) / self.block).min(MAX_GAP_BLOCKS);
        let block = self.block;
        (1..=limit).map(move |n| n * block)
    }

    // The second run starts at least one block before the signature.
    // The jump limit is measured from the end of the first run.
    fn backwards(&self, split: u64) -> impl Iterator<Item = i64> + use<> {
        let block = self.block;
        let limit = (self.header / block).min(MAX_GAP_BLOCKS.saturating_sub(split / block));
        (1..=limit).map(move |n| -((split + n * block) as i64))
    }

    fn jumps(&self, split: u64) -> impl Iterator<Item = i64> + use<> {
        self.skips(split)
            .map(|skip| skip as i64)
            .chain(self.backwards(split))
    }

    fn mapped(&self, gap: Gap) -> io::Result<View<'a>> {
        self.spend(1024)?;
        self.source.skipping(self.header, gap, self.max)
    }

    /// Cross-check the specialized search against the ordinary format probe.
    /// Never prefer the first of two plausible sets of source addresses.
    fn validate(&mut self, view: &View<'_>, expected: Option<u64>) -> io::Result<()> {
        let mut runs = view.runs().to_vec();
        let last = runs.last_mut().expect("mapped candidate");
        let split = view.len() - last.size;
        let Some(e) = optional(extra::probe(self.key, view))? else {
            return Ok(());
        };
        if e.size <= split || e.size > view.len() || expected.is_some_and(|n| n != e.size) {
            return Ok(());
        }
        if self.key == "png" && !pages::pixels(self, view, e.size)? {
            return Ok(());
        }
        last.size = e.size - split;
        if let Some((_, other)) = &self.found {
            self.ambiguous |= &runs != other;
        } else {
            self.found = Some((e, runs));
        }
        Ok(())
    }
}

/// Apply the same image data checks to manually mapped and discovered fragments.
pub(crate) fn check_payload(ext: &str, view: &View<'_>, budget: &AtomicU64) -> io::Result<bool> {
    let s = Search::new(ext, view, 0, 512, view.len(), budget)?;
    match ext {
        "png" => pages::pixels(&s, view, view.len()),
        "jpg" => jpeg::valid(&s),
        _ => Ok(true),
    }
}

pub(crate) fn search(
    key: &str,
    source: &View<'_>,
    header: u64,
    opts: &Options,
    remaining: &mut u64,
) -> io::Result<Outcome> {
    let block = opts.fragment_block_size;
    // The allocation grid is anchored at the signature. A leading
    // partial unit cannot be the start of a run.
    let available = source.len() - header % block;
    let max = available.min(opts.max_file_size).min(CANDIDATE_WORK);
    if max <= block || source.len() - header < block || (header < block && available <= 2 * block) {
        return Ok(Outcome::Keep);
    }
    let allowance = (*remaining).min(CANDIDATE_WORK);
    let budget = AtomicU64::new(allowance);
    let mut s = Search::new(key, source, header, block, max, &budget)?;
    let result = s.spend(1024).and_then(|()| {
        if opts.mode_ext2 {
            chain::indirect::search(&mut s)?;
        }
        // A validated indirect layout takes precedence over brute force.
        if !opts.fragments || s.found.is_some() {
            return Ok(());
        }
        match key {
            "jpg" => jpeg::search(&mut s),
            "png" | "ogg" => pages::search(&mut s),
            "gz" => archives::gzip(&mut s),
            "zip" => archives::zip(&mut s),
            _ => Ok(()),
        }?;
        if s.found.is_none() && s.max > 2 * block && (key != "jpg" || !s.keep_original) {
            chain::search(&mut s)?;
        }
        Ok(())
    });
    *remaining -= allowance - budget.load(Ordering::Relaxed);
    match result {
        Err(err)
            if err
                .get_ref()
                .is_some_and(|cause| cause.is::<BudgetExceeded>()) =>
        {
            return Ok(Outcome::Limited {
                keep_original: s.keep_original,
            });
        }
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(Outcome::Reject),
        Err(err) => return Err(err),
        Ok(()) => (),
    }
    Ok(if s.ambiguous {
        Outcome::Ambiguous
    } else if let Some((e, runs)) = s.found {
        Outcome::Joined(e, runs)
    } else if s.keep_original {
        Outcome::Keep
    } else {
        Outcome::Reject
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cancel, Integrity, output::Output};
    use std::{
        fs,
        io::{Read, Seek, SeekFrom, Write},
    };

    #[test]
    fn seek_and_read_across_join_share_one_budget() -> io::Result<()> {
        let mut f = tempfile::tempfile()?;
        f.write_all(b"--abc1234def++")?;
        let cancel = Cancel::default();
        let bytes = AtomicU64::new(6);
        let raw = View::new(&f, 2, 12, &cancel)?.with_probe_budget(&bytes);
        let gap = Gap { split: 3, skip: 4 };
        let mut v = raw.skipping(0, gap, 6)?;
        assert_eq!(v.seek(SeekFrom::End(-5))?, 1);
        let mut b = [0; 4];
        v.read_exact(&mut b)?;
        assert_eq!(&b, b"bcde");
        assert_eq!(read::<2>(&v.clone(), 2)?, *b"cd");
        assert!(read::<1>(&raw, 0).is_err());
        assert!(v.skipping(0, gap, 6).is_err());
        assert!(
            raw.skipping(
                0,
                Gap {
                    split: 3,
                    skip: i64::MAX
                },
                6
            )
            .is_err()
        );
        assert!(raw.skipping(0, Gap { split: 3, skip: 9 }, 6).is_err());
        Ok(())
    }

    #[test]
    fn seek_suffix_and_mapping_validation_across_reordered_runs() -> io::Result<()> {
        let mut f = tempfile::tempfile()?;
        f.write_all(b"--abef..cdgh++")?;
        let cancel = Cancel::default();
        let raw = View::new(&f, 1, 11, &cancel)?.suffix(1)?;
        let runs = [0, 6, 2, 8].map(|offset| Fragment { offset, size: 2 });
        let mapped = raw.mapped(runs.to_vec())?;
        assert_eq!(read::<8>(&mapped, 0)?, *b"abcdefgh");
        assert_eq!(read::<4>(&mapped.suffix(1)?.suffix(2)?, 0)?, *b"defg");
        let mut reader = mapped.suffix(2)?;
        reader.seek(SeekFrom::End(-5))?;
        let mut tail = Vec::new();
        reader.read_to_end(&mut tail)?;
        assert_eq!(tail, b"defgh");
        for bad in [0, 1, 4, 7, 9, u64::MAX] {
            let mut invalid = runs.clone();
            invalid[3].offset = bad;
            assert!(raw.mapped(invalid.to_vec()).is_err(), "offset {bad}");
        }
        Ok(())
    }

    #[test]
    fn work_limit_is_distinct_from_cancellation_and_actual_io_error() -> io::Result<()> {
        let f = tempfile::tempfile()?;
        f.set_len(4096)?;
        let cancel = Cancel::default();
        let raw = View::new(&f, 0, 4096, &cancel)?;
        let opts = Options {
            fragments: true,
            ..Options::default()
        };
        let mut remaining = 1024;
        assert!(matches!(
            search("png", &raw, 0, &opts, &mut remaining)?,
            Outcome::Limited { .. }
        ));
        assert_eq!(remaining, 0);
        f.set_len(1)?;
        remaining = run_budget(4096);
        assert!(
            search("png", &raw, 0, &opts, &mut remaining)
                .is_err_and(|e| e.to_string().contains("shortened"))
        );
        cancel.cancel();
        assert!(
            search("jpg", &raw, 0, &opts, &mut remaining)
                .is_err_and(|e| e.to_string() == "cancelled")
        );
        Ok(())
    }

    #[test]
    fn cancellation_during_copy_cleans_up_both_runs() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let dst = dir.path().join("out");
        let mut out = Output::new(Some(&dst), &Options::default())?;
        let f = tempfile::tempfile()?;
        f.set_len(300_000)?;
        let cancel = Cancel::default();
        let v = View::new(&f, 0, 300_000, &cancel)?.skipping(
            0,
            Gap {
                split: 512,
                skip: 1024,
            },
            256_000,
        )?;
        let e = Extent {
            size: v.len(),
            extension: "png".into(),
            integrity: Integrity::Checksum,
        };
        let err = out
            .publish(&v, 0, &e, |n| {
                assert!(n > 512 && n < e.size);
                cancel.cancel()
            })
            .unwrap_err();
        assert_eq!(err.to_string(), "cancelled");
        assert_eq!(fs::read_dir(&dst)?.count(), 1);
        assert_eq!(fs::metadata(dst.join("manifest.jsonl"))?.len(), 0);
        Ok(())
    }
}
