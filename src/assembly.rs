//! Reassemble recorded physical ranges without alignment, distance or forward-order assumptions.
use crate::{
    Cancel, Fragment, ImageSource, Integrity, Options, View, catalog, filesystem, invalid, output,
    source::Snapshot,
};
use serde::Serialize;
use std::{io, path::Path, sync::atomic::AtomicU64};

const MAX_RUNS: usize = 65_536;
const PERMUTATION_BUDGET: u64 = 512 << 20;

/// Optional evidence for validating an externally supplied fragment map.
#[derive(Clone, Copy, Default)]
pub struct Checks<'a> {
    /// Require an exact boundary from this built-in key, including its header.
    pub format: Option<&'a str>,
    /// Check against an independently known digest of the entire original.
    pub sha256: Option<&'a str>,
    /// Test all permutations of up to eight runs. Requires independent evidence.
    pub reorder: bool,
}

#[derive(Debug, Serialize)]
pub struct Assembly {
    pub fragments: Vec<Fragment>,
    pub bytes: u64,
    pub sha256: String,
    pub digest_matched: bool,
    pub integrity: Option<Integrity>,
    pub extension: Option<String>,
    pub orders_checked: u32,
}

struct Mapping<'a> {
    file: &'a dyn ImageSource,
    // Logical start, absolute physical start. Final sentinel stores EOF.
    index: Vec<(u64, u64)>,
}
impl ImageSource for Mapping<'_> {
    fn read_chunk(&self, at: u64, dest: &mut [u8]) -> io::Result<usize> {
        let next = self.index.partition_point(|&(p, _)| p <= at);
        let Some(&(end, _)) = self.index.get(next) else {
            return Ok(0);
        };
        let (start, offset) = self.index[next - 1];
        let n = (end - at).min(dest.len() as u64) as usize;
        self.file.read_chunk(offset + (at - start), &mut dest[..n])
    }
}
impl<'a> Mapping<'a> {
    fn new(file: &'a dyn ImageSource, runs: &[Fragment]) -> Self {
        let mut index = Vec::with_capacity(runs.len() + 1);
        let mut logical = 0;
        for r in runs {
            index.push((logical, r.offset));
            logical += r.size;
        }
        index.push((logical, 0));
        Self { file, index }
    }
}

fn validate(runs: &[Fragment], size: u64) -> io::Result<u64> {
    if runs.is_empty() || runs.len() > MAX_RUNS {
        return Err(invalid("supply between 1 and 65536 fragments"));
    }
    let mut spans: Vec<_> = runs.iter().collect();
    spans.sort_unstable_by_key(|r| r.offset);
    let mut end = 0;
    let mut total = 0;
    for r in spans {
        if r.size == 0 || r.offset < end || r.offset > size || r.size > size - r.offset {
            return Err(invalid("empty, overlapping or out-of-image fragment"));
        }
        end = r.offset + r.size;
        total += r.size; // disjoint and bounded by the same u64-sized image
    }
    Ok(total)
}

// Lexicographic permutation of distinct physical starts, no recursive allocation.
fn advance(runs: &mut [Fragment]) -> bool {
    let Some(i) = runs.windows(2).rposition(|w| w[0].offset < w[1].offset) else {
        return false;
    };
    let j = runs
        .iter()
        .rposition(|r| r.offset > runs[i].offset)
        .unwrap();
    runs.swap(i, j);
    runs[i + 1..].reverse();
    true
}

fn probe(
    view: &View<'_>,
    budget: &AtomicU64,
    signatures: &[crate::Signature],
) -> io::Result<Option<crate::Extent>> {
    for sig in signatures {
        if (sig.magic.len() + sig.offset) as u64 > view.len() {
            continue;
        }
        let mut magic = vec![0; sig.magic.len()];
        view.read_at(sig.offset as u64, &mut magic)?;
        if magic != sig.magic {
            continue;
        }
        match catalog::probe(sig, view) {
            Ok(Some(e))
                if e.size == view.len()
                    && matches!(e.integrity, Integrity::Checksum | Integrity::Structural) =>
            {
                match crate::fragments::check_payload(&e.extension, view, budget) {
                    Ok(true) => return Ok(Some(e)),
                    Ok(false) => (),
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => (),
                    Err(e) => return Err(e),
                }
            }
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => (),
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

/// Save one assembled file to a fresh destination. Runs use absolute image byte
/// offsets in logical copy order. Without evidence this is an unverified export.
/// With reordering, reject all ambiguous results, even if their bytes coincide.
pub fn assemble(
    image: &Path,
    destination: &Path,
    fragments: &[Fragment],
    checks: Checks<'_>,
    cancel: &Cancel,
) -> io::Result<Assembly> {
    if checks.reorder
        && (fragments.len() > 8 || (checks.format.is_none() && checks.sha256.is_none()))
    {
        return Err(invalid(
            "reordering requires a format or SHA-256 and at most eight fragments",
        ));
    }
    if checks
        .sha256
        .is_some_and(|d| d.len() != 64 || !d.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(invalid("expected a 64-digit hexadecimal SHA-256"));
    }
    let signatures = checks
        .format
        .map(|key| {
            catalog::signatures(&Options {
                extended: true,
                formats: vec![key.into()],
                ..Options::default()
            })
        })
        .transpose()?;
    let snapshot = Snapshot::open(image)?;
    let bytes = validate(fragments, snapshot.size)?;
    let allowance = if checks.reorder {
        PERMUTATION_BUDGET
    } else {
        bytes.saturating_mul(16).saturating_add(64 << 20)
    };
    let budget = AtomicU64::new(allowance);
    let mut runs = fragments.to_vec();
    let mut orders_checked = 1;
    if checks.reorder {
        runs.sort_unstable_by_key(|r| r.offset);
        let mut found = None;
        loop {
            if cancel.cancelled() {
                return Err(io::Error::other("cancelled"));
            }
            let mapping = Mapping::new(&snapshot.file, &runs);
            let view = View::new(&mapping, 0, bytes, cancel)?.with_probe_budget(&budget);
            let matches_format = match &signatures {
                Some(keys) => probe(&view, &budget, keys)?.is_some(),
                None => true,
            };
            if matches_format
                && match checks.sha256 {
                    Some(d) => output::copy_hash(view, io::sink())?
                        .0
                        .eq_ignore_ascii_case(d),
                    None => true,
                }
            {
                if found.is_some() {
                    return Err(invalid(
                        "multiple fragment orders match the supplied evidence",
                    ));
                }
                found = Some(runs.clone());
            }
            if !advance(&mut runs) {
                break;
            }
            orders_checked += 1;
        }
        runs = found.ok_or_else(|| invalid("no fragment order matched the supplied evidence"))?;
    }
    let mapping = Mapping::new(&snapshot.file, &runs);
    let mut file = filesystem::stage(destination)?;
    let (sha256, n) = output::copy_hash(View::new(&mapping, 0, bytes, cancel)?, &mut file)?;
    if n != bytes
        || checks
            .sha256
            .is_some_and(|d| !d.eq_ignore_ascii_case(&sha256))
    {
        return Err(invalid(
            "assembled file failed size or SHA-256 verification",
        ));
    }
    // Validate exactly the bytes that will be published, including for ordered maps.
    let evidence =
        if let Some(keys) = signatures {
            let view = View::new(&file, 0, n, cancel)?.with_probe_budget(&budget);
            Some(probe(&view, &budget, &keys)?.ok_or_else(|| {
                invalid("format check failed or no exact boundary for these bytes")
            })?)
        } else {
            None
        };
    filesystem::publish(file, destination, &snapshot, cancel)?;
    Ok(Assembly {
        fragments: runs,
        bytes,
        sha256,
        digest_matched: checks.sha256.is_some(),
        integrity: evidence.as_ref().map(|e| e.integrity),
        extension: evidence.map(|e| e.extension),
        orders_checked,
    })
}
