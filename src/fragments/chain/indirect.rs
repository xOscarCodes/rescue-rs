//! PhotoRec's psearch.h:ind_block and psearchn.c skip heuristic.
//! Block numbers are a pattern only. Never dereference them. A proposed
//! gap requires a validated logical stream before publication.
use super::*;

fn indirect(bytes: &[u8]) -> bool {
    let mut words = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_le_bytes);
    let mut prev = words.next().unwrap();
    if prev == 0 {
        return false;
    }
    let double = bytes.len() as u32 / 4 + 1;
    let mut stride = 1;
    for (i, word) in words.by_ref().enumerate() {
        if word == 0 {
            return words.all(|n| n == 0);
        }
        if i == 0 && prev.checked_add(double) == Some(word) {
            stride = double;
        }
        if prev.checked_add(stride) != Some(word) {
            return false;
        }
        prev = word;
    }
    true
}

// A double-indirect block and the first indirect block can be adjacent.
// Coalesce that gap so no empty run reaches View::mapped or the manifest.
fn skip(s: &Search<'_>, path: &Path, split: u64) -> io::Result<Path> {
    s.spend(512 + (path.runs.len() as u64).pow(2))?;
    let mut next = path.clone();
    if split == path.split {
        let tail = next.runs.last_mut().unwrap();
        tail.offset += s.block;
        tail.size = (s.source.len() - tail.offset).min(s.max - split);
    } else {
        next.jump(s, split, s.block as i64)
            .ok_or_else(|| crate::invalid("invalid indirect block mapping"))?;
    }
    Ok(next)
}

// Test a hypothesis and bound the scan for the next gap by the first
// damaged record or decoder error. A long good prefix can precede it.
fn damage(
    s: &mut Search<'_>,
    v: &View<'_>,
    record: u64,
    archive: Option<&Window>,
) -> io::Result<Option<(u64, u64)>> {
    let first = v.runs().first().map(|r| r.size);
    match s.key {
        "png" | "ogg" => {
            if let Some(w) = pages::damage(s, v, record)? {
                return Ok(Some((w.lo, w.hi)));
            }
            if first.is_some() {
                s.validate(v, None)?;
            }
        }
        "jpg" => {
            // Unlike unrestricted JPEG search, test even distant pointer
            // blocks. The decoder still excludes joins inside APP metadata.
            if let Some(w) = jpeg::advance(s, v, first)? {
                return Ok(Some((0, w.hi)));
            }
        }
        "gz" => {
            if let Some(w) = archive {
                let stop = archives::gzip_frontier(s, v, w.lo)?;
                return Ok(Some((w.lo, stop)));
            }
        }
        "zip" => {
            if let Some(w) = archive {
                if first.is_some() {
                    archives::validate(s, v, w)?;
                }
                return Ok(Some((w.lo, w.hi)));
            }
        }
        _ => (),
    }
    Ok(None)
}

pub(in crate::fragments) fn search(s: &mut Search<'_>) -> io::Result<()> {
    let direct = 12 * s.block;
    if s.max <= direct || s.image.len() <= direct + s.block {
        return Ok(());
    }
    let archive = if matches!(s.key, "zip" | "gz") {
        archives::window(s)?
    } else {
        None
    };
    let start = if s.key == "png" { 8 } else { 0 };
    let mut paths = vec![(Path::root(s), start)];
    let mut buf = Vec::new();
    // Try the fewest omissions first. Check the whole successful depth
    // for competing addresses, even if they give identical bytes.
    for depth in 0..=MAX_GAP_BLOCKS {
        let mut next = Vec::new();
        let mut overflow = false;
        for (path, record) in paths {
            let v = if depth == 0 {
                s.image.clone()
            } else {
                s.source.mapped(path.runs.clone())?
            };
            let window = optional(damage(s, &v, record, archive.as_ref()))?;
            if s.ambiguous {
                return Ok(());
            }
            let Some((lo, hi)) = window else { continue };
            if s.found.is_some() || overflow {
                continue;
            }
            let mut split = lo.max(direct).max(path.split).next_multiple_of(s.block);
            let end = hi.min(path.len());
            while split < end {
                // Only the final run can still be split. A complete skipped
                // block must leave at least one physical byte for that run.
                let pos = path.tail().offset + (split - path.split);
                let bound = (s.source.len() - pos - 1).min(65536) / s.block;
                let count = bound.min((end - split).div_ceil(s.block));
                if count == 0 {
                    break;
                }
                buf.resize((count * s.block) as usize, 0);
                s.source.read_at(pos, &mut buf)?;
                for block in buf.chunks_exact(s.block as usize) {
                    if indirect(block) {
                        if next.len() == MAX_PENDING || depth == MAX_GAP_BLOCKS {
                            overflow = true;
                            break;
                        }
                        next.push((skip(s, &path, split)?, lo));
                    }
                    split += s.block;
                }
                if overflow {
                    break;
                }
            }
        }
        if s.found.is_some() {
            return Ok(());
        }
        if overflow {
            return limited();
        }
        if next.is_empty() {
            return Ok(());
        }
        paths = next;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cancel, ImageSource};

    #[test]
    fn indirect_pointer_sequences() {
        let test = |prefix: &[u32]| {
            let mut block = vec![0; 512];
            for (dst, word) in block.as_chunks_mut::<4>().0.iter_mut().zip(prefix) {
                dst.copy_from_slice(&word.to_le_bytes());
            }
            indirect(&block)
        };
        assert!(test(&[5]));
        assert!(test(&[8, 9, 10]));
        assert!(test(&[1, 130, 259]));
        assert!(test(&(1..=128).collect::<Vec<_>>()));
        for bad in [
            &[0][..],
            &[0, 1],
            &[1, 0, 3],
            &[5, 6, 8],
            &[5, 134, 135],
            &[u32::MAX, 128],
        ] {
            assert!(!test(bad), "{bad:?}");
        }
    }

    #[test]
    fn indirect_search_propagates_source_errors_cancel_and_work_limits() -> io::Result<()> {
        struct Source<'a> {
            bytes: Vec<u8>,
            cancel: &'a Cancel,
            case: &'a str,
        }
        impl ImageSource for Source<'_> {
            fn read_chunk(&self, offset: u64, dst: &mut [u8]) -> io::Result<usize> {
                if offset == 12 * 512 {
                    match self.case {
                        "cancelled" => self.cancel.cancel(),
                        "failed" => return Err(io::Error::other("failed")),
                        _ => (),
                    }
                }
                dst.copy_from_slice(&self.bytes[offset as usize..][..dst.len()]);
                Ok(dst.len())
            }
        }
        for case in ["cancelled", "failed", "limit"] {
            let cancel = Cancel::default();
            let mut bytes = vec![0; 20 * 512];
            bytes[8..12].copy_from_slice(&8192u32.to_be_bytes());
            bytes[12..16].copy_from_slice(b"IDAT");
            bytes[12 * 512] = 17;
            let src = Source {
                bytes,
                cancel: &cancel,
                case,
            };
            let raw = View::new(&src, 0, src.bytes.len() as u64, &cancel)?;
            let opts = Options {
                mode_ext2: true,
                ..Options::default()
            };
            let mut left = if case == "limit" {
                10_000
            } else {
                CANDIDATE_WORK
            };
            let result = crate::fragments::search("png", &raw, 0, &opts, &mut left);
            if case == "limit" {
                assert!(matches!(result?, Outcome::Limited { .. }));
                assert!(left < 1024);
            } else {
                assert!(result.is_err_and(|e| e.to_string() == case));
            }
        }
        Ok(())
    }
}
