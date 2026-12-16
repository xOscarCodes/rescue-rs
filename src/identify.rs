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
    if opts.max_file_size == 0 {
        return Err(invalid("max_file_size must be positive"));
    }
    if cancel.cancelled() {
        return Err(io::Error::other("cancelled"));
    }
    let input = Snapshot::raw(path)?;
    let limit = input.size.min(opts.max_file_size);
    // Same aggregate read budget as scanning an equivalent range.
    let budget = AtomicU64::new(limit.saturating_mul(16).saturating_add(64 << 20));
    let view = View::new(&input.file, 0, limit, cancel)?.with_probe_budget(&budget);
    let result = classify(&view, input.size, opts)?;
    input.check()?;
    Ok(result)
}

fn classify(v: &View<'_>, file_size: u64, opts: &Options) -> io::Result<Option<Identification>> {
    let mut scan = opts.clone();
    scan.formats.retain(|key| key != "tga");
    let mut signatures = catalog::signatures(&scan)?;
    if signatures.iter().any(|s| s.key == "tga") {
        return Err(invalid("tga is reserved for built-in file identification"));
    }
    if opts.formats.is_empty() || opts.formats.len() != scan.formats.len() {
        if let Some(size) = tga::size(v)? {
            return Ok(Some(Identification {
                family: "tga".into(),
                extension: "tga".into(),
                size,
                file_size,
                integrity: Integrity::Structural,
            }));
        }
        // An explicitly TGA-only selection must not fall back to all formats.
        if !opts.formats.is_empty() && scan.formats.is_empty() {
            return Ok(None);
        }
    }

    // Read the signature region once. Test each pattern only at its registered
    // offset, even if a matching embedded file exists farther into this input.
    let span = signatures
        .iter()
        .map(|s| s.offset + s.magic.len())
        .max()
        .unwrap_or(0);
    let mut header = vec![0; v.len().min(span.max(512) as u64) as usize];
    v.read_at(0, &mut header)?;
    signatures.retain(|s| {
        header
            .get(s.offset..)
            .is_some_and(|b| b.starts_with(&s.magic))
            && (!s.structured || catalog::prefilter(&s.key, &header))
    });
    signatures.sort_by_key(|s| (!s.structured, Reverse(s.magic.len())));
    let mut fallback = None;
    for sig in signatures {
        let minimum = (sig.offset + sig.magic.len()) as u64;
        let mut hit = Identification {
            family: sig.key.clone(),
            extension: sig.key.clone(),
            size: v.len(),
            file_size,
            integrity: Integrity::Estimated,
        };
        if sig.structured {
            match catalog::probe(&sig, v) {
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
