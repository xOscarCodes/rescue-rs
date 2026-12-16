//! Many different source runs decode to exactly the same failed prefix
//! (e.g., sectors of zeroes can be legal Huffman data). Share the failures,
//! never the successful mappings, and stream large frontiers one depth at
//! a time rather than dropping discontiguous candidates.
use super::*;
use std::collections::HashMap;

// These limits affect only the optimization. On a miss use the ordinary
// mapped decoder, with the same read and work budget.
const PREFIX: usize = 16;
const MAX_FAILURES: usize = 2048;

#[derive(Hash, PartialEq, Eq)]
struct Key {
    blocks: [u16; PREFIX],
    len: u64,
    first_split: u64,
}

struct Cache {
    base: u64,
    ids: Vec<u16>,
    failures: HashMap<Key, (u64, u64)>,
}

impl Cache {
    fn build(s: &Search<'_>) -> io::Result<Self> {
        // At most 512 complete blocks, clipped to 1 MiB per side.
        let b = s.block;
        let radius = (4 * MAX_GAP_BLOCKS).min((1 << 20) / b);
        let base = s.header - radius.min(s.header / b) * b;
        let end = s.header.saturating_add(radius * b).min(s.source.len());
        let mut ids = Vec::new();
        let mut names = HashMap::new();
        let mut pos = base;
        while pos < end {
            let n = (end - pos).min(b);
            let mut data = vec![0u8; n as usize];
            s.source.read_at(pos, &mut data)?;
            // Compare whole blocks, including length. Hash collisions
            // cannot turn an unrelated continuation into a cache hit.
            let next = names.len() as u16;
            ids.push(*names.entry(data).or_insert(next));
            pos += n;
        }
        Ok(Self {
            base,
            ids,
            failures: HashMap::new(),
        })
    }

    fn key(&self, path: &Path, b: u64) -> Option<Key> {
        if path.split >= PREFIX as u64 * b {
            return None;
        }
        let mut key = Key {
            blocks: [0; PREFIX],
            // Distinguish EOF exactly on the last cached byte from a
            // longer file. At EOF the decoder can try one more split.
            len: path.len().min(PREFIX as u64 * b + 1),
            first_split: path.runs[0].size,
        };
        let mut dest = &mut key.blocks[..];
        for r in &path.runs {
            let index = usize::try_from(r.offset.checked_sub(self.base)? / b).ok()?;
            let count = r.size.div_ceil(b).min(dest.len() as u64) as usize;
            dest[..count].copy_from_slice(self.ids.get(index..index.checked_add(count)?)?);
            dest = &mut dest[count..];
            if dest.is_empty() {
                break;
            }
        }
        Some(key)
    }

    fn test(&mut self, s: &mut Search<'_>, path: &Path) -> io::Result<Option<Window>> {
        s.spend(64 + path.runs.len() as u64)?;
        let key = self.key(path, s.block);
        if let Some((lo, hi)) = key.as_ref().and_then(|k| self.failures.get(k)) {
            return Ok(Some(Window::without_crc(*lo, *hi)));
        }
        s.spend(512 + (path.runs.len() as u64).pow(2))?;
        let v = s.source.mapped(path.runs.clone())?;
        let result = jpeg::advance(s, &v, Some(path.runs[0].size))?;
        if let (Some(window), Some(k)) = (&result, key)
            && self.failures.len() < MAX_FAILURES
            // Never cache a failure beyond the bytes covered by the key.
            && window.hi <= PREFIX as u64 * s.block
        {
            self.failures.insert(k, (window.lo, window.hi));
        }
        Ok(result)
    }
}

#[derive(Default)]
struct Next {
    paths: Vec<(Path, Window)>,
    overflow: bool,
    capacity: usize,
}

fn expand(
    s: &mut Search<'_>,
    path: &mut Path,
    window: &Window,
    depth: usize,
    next: &mut Next,
    cache: &mut Cache,
) -> io::Result<()> {
    let b = s.block;
    let first = window.lo.div_ceil(b).max(path.split / b + 1);
    let last = ((window.hi.min(s.max) - 1) / b).min(path.len() / b);
    if first > last {
        return Ok(());
    }
    if path.runs.len() == MAX_RUNS {
        return limited();
    }
    for split in (first..=last).map(|i| i * b) {
        let at = path.tail().offset + (split - path.split);
        let lower = (at / b).min(MAX_GAP_BLOCKS) as i64;
        let upper = ((s.source.len() - at).saturating_sub(1) / b).min(MAX_GAP_BLOCKS) as i64;
        for jump in -lower..=upper {
            if matches!(jump, -1 | 0) {
                continue;
            }
            s.spend(32 + path.runs.len() as u64)?;
            let Some(prev) = path.jump(s, split, jump * b as i64) else {
                continue;
            };
            if let Some(bad) = cache.test(s, path)?
                && bad.hi > path.split + b
            {
                if depth > 1 {
                    expand(s, path, &bad, depth - 1, next, cache)?;
                } else if next.paths.len() < next.capacity {
                    next.paths.push((path.clone(), bad));
                } else {
                    next.overflow = true;
                }
            }
            path.undo(prev);
            if s.ambiguous {
                return Ok(());
            }
        }
    }
    Ok(())
}

pub(super) fn search(s: &mut Search<'_>) -> io::Result<()> {
    let Some(window) = jpeg::advance(s, &s.image.clone(), None)? else {
        return Ok(());
    };
    // A rejected signature before the first legal split is common in
    // unstructured input. Avoid indexing the surrounding blocks in that case.
    let first = window.lo.next_multiple_of(s.block).max(s.block);
    if first >= window.hi.min(s.max) || first > s.image.len() {
        return Ok(());
    }
    let mut cache = Cache::build(s)?;
    let mut pending = vec![(Path::root(s), window)];
    let mut depth = 1;
    while !pending.is_empty() {
        let mut next = Next {
            capacity: MAX_PENDING - pending.len(),
            ..Next::default()
        };
        for (path, window) in &mut pending {
            expand(s, path, window, depth, &mut next, &mut cache)?;
            if s.ambiguous {
                return Ok(());
            }
        }
        if s.found.is_some() {
            return Ok(());
        }
        if next.overflow {
            // Replay this frontier with one extra jump. No successful
            // depth can be accepted until all competing paths were tested.
            depth += 1;
        } else {
            pending = next.paths;
            depth = 1;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cancel, ImageSource};

    #[test]
    fn index_uses_the_same_read_budget_and_cancel_flag_as_the_decoder() -> io::Result<()> {
        struct Source<'a> {
            cancel: Option<&'a Cancel>,
        }
        impl ImageSource for Source<'_> {
            fn read_chunk(&self, offset: u64, dst: &mut [u8]) -> io::Result<usize> {
                dst.fill(0);
                if offset == 512 {
                    // APP ends exactly at the first legal split. The
                    // malformed marker after it starts the search.
                    dst[..6].copy_from_slice(&[0xff, 0xd8, 0xff, 0xe1, 1, 0xfc]);
                }
                if offset == 0
                    && let Some(cancel) = self.cancel
                {
                    cancel.cancel();
                }
                Ok(dst.len())
            }
        }
        for stop in [false, true] {
            let cancel = Cancel::default();
            let source = Source {
                cancel: stop.then_some(&cancel),
            };
            // Enough for the first decoder buffer and one index block.
            let budget = AtomicU64::new(2048 + 512);
            let view = View::new(&source, 0, 8192, &cancel)?;
            let mut s = Search::new("jpg", &view, 512, 512, view.len(), &budget)?;
            let err = search(&mut s).unwrap_err();
            if stop {
                assert_eq!(err.to_string(), "cancelled");
            } else {
                assert!(err.get_ref().is_some_and(|e| e.is::<BudgetExceeded>()));
            }
            assert!(s.found.is_none());
        }
        Ok(())
    }
}
