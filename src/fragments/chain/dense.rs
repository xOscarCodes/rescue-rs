//! Meet in the middle for a checksum record shuffled across nearby units.
//! A CRC-32 contributes independently at each fixed logical position:
//! CRC(A || B) = shift(CRC(A), len(B)) XOR CRC(B). Fold the expected CRC
//! into the last slot and the fixed prefix into the first half. A complete
//! mapping must give the same value on each side of the join.
use super::*;

// For n trailing units choose the widest pool with at most 10! orders
// and at most 10P5 = 30,240 orders per half. Short records can cover the
// entire cache (64 on either side of each position, excluding the prefix).
const POOL: [usize; 11] = [0, 128, 129, 130, 45, 22, 15, 11, 10, 10, 10];
const MAX_UNITS: usize = POOL.len() - 1;

#[derive(Default, Clone, Copy)]
struct Half {
    crc: u32,
    len: u8,
    order: [u8; MAX_UNITS / 2],
}

impl Half {
    fn slots(&self) -> &[u8] {
        &self.order[..self.len as usize]
    }
}

fn enumerate(
    s: &mut Search<'_>,
    rows: &[Vec<Option<u32>>],
    half: Half,
    visit: &mut impl FnMut(&mut Search<'_>, Half) -> io::Result<()>,
) -> io::Result<()> {
    s.spend(96)?;
    let Some((row, rest)) = rows.split_first() else {
        return visit(s, half);
    };
    for (i, &weight) in row.iter().enumerate() {
        if let Some(crc) = weight
            && !half.slots().contains(&(i as u8))
        {
            let mut next = half;
            next.crc ^= crc;
            next.order[half.len as usize] = i as u8;
            next.len += 1;
            enumerate(s, rest, next, visit)?;
            if s.ambiguous {
                break;
            }
        }
    }
    Ok(())
}

// Reserve the verified prefix, including any runs accepted in prior records.
// Prefer nearer units, trying the forward side first on ties. Include the
// maximum forward displacement of the last slot as well as the first.
fn neighbors(s: &Search<'_>, path: &Path, start: u64, count: usize, limit: usize) -> Vec<u64> {
    let anchor = start - s.block;
    let mut offsets = Vec::with_capacity(limit);
    for n in 1..=MAX_GAP_BLOCKS + count as u64 {
        let distance = n * s.block;
        for offset in [anchor.checked_add(distance), anchor.checked_sub(distance)]
            .into_iter()
            .flatten()
        {
            if offset >= s.source.len()
                || offset < start.saturating_sub(MAX_GAP_BLOCKS * s.block)
                || (path.tail().offset..start).contains(&offset)
                || path.runs[..path.runs.len() - 1]
                    .iter()
                    .any(|r| (r.offset..r.offset + r.size).contains(&offset))
            {
                continue;
            }
            offsets.push(offset);
            if offsets.len() == limit {
                return offsets;
            }
        }
    }
    offsets
}

// Convert matching slot numbers to ordinary runs. Contiguous neighbors
// coalesce and the final run can continue into the next checksum record.
fn mapping(
    s: &Search<'_>,
    path: &Path,
    first: u64,
    offsets: &[u64],
    order: impl Iterator<Item = u8>,
) -> Option<Path> {
    let mut joined = path.clone();
    for (i, slot) in order.enumerate() {
        let split = first + i as u64 * s.block;
        if split > joined.len() {
            return None;
        }
        let offset = offsets[slot as usize];
        let next = joined.tail().offset + (split - joined.split);
        if offset != next {
            // Opposite edges of the cache can be more than one jump apart.
            if offset.abs_diff(next) > MAX_GAP_BLOCKS * s.block {
                return None;
            }
            let delta = i128::from(offset) - i128::from(next);
            joined.jump(s, split, delta as i64)?;
        }
    }
    (joined.runs.len() > path.runs.len()).then_some(joined)
}

// Replace the narrower multi-jump enumeration only when the checksum
// covers every possible split. Keep the ordinary walk for a split header,
// a split trailer or a ZIP directory starting on its own block.
pub(super) fn covers(stage: &Stage, first: u64, block: u64) -> bool {
    let splits = stage.last - first + 1;
    (2..=3).contains(&splits)
        && stage.root + splits as usize <= MAX_RUNS
        && stage.table.as_ref().is_some_and(|table| {
            table.first == first * block
                && table.check.end >= stage.last * block
                && table.check.end + table.check.crc.size() > stage.last * block
        })
}

pub(super) fn search(
    s: &mut Search<'_>,
    stage: &mut Stage,
    path: &Path,
    depth: Option<u64>,
    pending: &mut Pending,
) -> io::Result<()> {
    let Some(table) = &stage.table else {
        return Ok(());
    };
    let b = s.block;
    let first = table.first;
    let check = table.check;
    let trailer = check.crc.size();
    let count = (check.end + trailer - first).div_ceil(b) as usize;
    if !(1..=MAX_UNITS).contains(&count) || stage.root + count > MAX_RUNS {
        return Ok(());
    }
    let last_start = first + (count as u64 - 1) * b;
    // Leave trailers split between two units to the normal search.
    let Some(last_bytes) = check.end.checked_sub(last_start) else {
        return Ok(());
    };
    let start = path.tail().offset + (first - path.split);
    s.spend((2 * MAX_GAP_BLOCKS + count as u64) * stage.root as u64)?;
    let offsets = neighbors(s, path, start, count, POOL[count]);
    if offsets.len() < count {
        return Ok(());
    }

    // One precomputed CRC contribution per logical row and physical slot.
    // A partial unit can be used only at the end of a record.
    s.spend(96 * (count * offsets.len()) as u64)?;
    let mut weights = vec![vec![None; offsets.len()]; count];
    for (i, &offset) in offsets.iter().enumerate() {
        let idx = ((offset - table.base) / b) as usize;
        let available = s.source.len() - offset;
        // The right edge of the cache may have only a partial CRC.
        let full = (available >= b && idx + 1 < table.prefix.len())
            .then(|| table.prefix[idx + 1] ^ shift(table.prefix[idx], b));
        if let Some(crc) = full {
            for (row, weights) in weights[..count - 1].iter_mut().enumerate() {
                let end = first + (row as u64 + 1) * b;
                weights[i] = Some(shift(crc, check.end - end));
            }
        }
        let tail = if last_bytes == b {
            full
        } else {
            Some(table.tail[idx])
        };
        if available >= last_bytes + trailer
            && let Some(crc) = tail
            && let Some(expected) = check.crc.expected(s, offset + last_bytes)?
        {
            weights[count - 1][i] = Some(crc ^ expected);
        }
    }

    let (left, right) = weights.split_at(count / 2);
    let capacity = (offsets.len() - left.len() + 1..=offsets.len()).product();
    let mut prefixes = Vec::with_capacity(capacity);
    let initial = Half {
        crc: shift(table.initial, check.end - first),
        ..Half::default()
    };
    enumerate(s, left, initial, &mut |_, half| {
        prefixes.push(half);
        Ok(())
    })?;
    s.spend(256 * prefixes.len() as u64)?;
    prefixes.sort_unstable_by_key(|half| half.crc);

    enumerate(s, right, Half::default(), &mut |s, suffix| {
        let index = prefixes.partition_point(|p| p.crc < suffix.crc);
        for prefix in prefixes[index..].iter().take_while(|p| p.crc == suffix.crc) {
            // Charge even the rejected pairs. Repeated disk blocks can
            // produce large collision sets before the disjointness check.
            s.spend(96)?;
            if prefix.slots().iter().any(|i| suffix.slots().contains(i)) {
                continue;
            }
            s.spend((stage.root * count) as u64)?;
            let order = prefix.slots().iter().chain(suffix.slots()).copied();
            if let Some(joined) = mapping(s, path, first, &offsets, order)
                && depth.is_none_or(|n| joined.runs.len() == stage.root + n as usize)
            {
                stage.test(s, &joined, pending)?;
                if s.ambiguous {
                    break;
                }
            }
        }
        Ok(())
    })
}

/// A short DEFLATE payload or a member with a split name can end in
/// a unit which also contains the next mandatory ZIP signature. Filter
/// the final slot and try a partial inflate of each possible first slot.
/// At most two intermediate units remain. Keep the generic search for
/// expensive cases.
pub(super) fn zip_payload(
    s: &mut Search<'_>,
    stage: &mut Stage,
    path: &Path,
    first: u64,
    depth: u64,
    pending: &mut Pending,
) -> io::Result<bool> {
    if stage.table.is_some() {
        return Ok(false);
    }
    let Some(cursor) = &stage.zip else {
        return Ok(false);
    };
    let Some(descriptor) = cursor.tail_descriptor() else {
        return Ok(false);
    };
    let count = (stage.last - first + 1) as usize;
    let b = s.block;
    let rem = stage.window.hi % b;
    if !(2..=4).contains(&count) || stage.root + count > MAX_RUNS || rem == 0 {
        return Ok(false);
    }
    let first = first * b;
    let start = path.tail().offset + (first - path.split);
    s.spend((2 * MAX_GAP_BLOCKS + count as u64) * stage.root as u64)?;
    let offsets = neighbors(
        s,
        path,
        start,
        count,
        2 * MAX_GAP_BLOCKS as usize + count - 1,
    );
    // Only compare bytes in this unit. If the signature crosses
    // the boundary, the record walk must still find its entire suffix.
    let n = (b - rem).min(4);
    let mut tails = Vec::new();
    for (i, &offset) in offsets.iter().enumerate() {
        if s.source.len() - offset < rem + n {
            continue;
        }
        let mut bytes = [0; 4];
        let sig = &mut bytes[..n as usize];
        s.source.read_at(offset + rem, sig)?;
        let valid = if descriptor {
            b"PK\x07\x08".starts_with(sig)
        } else {
            b"PK\x01\x02".starts_with(sig) || b"PK\x03\x04".starts_with(sig)
        };
        if valid {
            tails.push(i as u8);
        }
    }
    if tails.is_empty() {
        return Ok(true);
    }
    let heads = if count >= 3 {
        cursor.first_slots(s, &path.view(s)?, first, &offsets)?
    } else {
        (0..offsets.len() as u8).collect()
    };
    let middle = offsets.len().pow((count - 2) as u32);
    let cost = 2048 + cursor.cost(&stage.window) + (stage.root as u64).pow(2);
    let orders = (heads.len() * middle * tails.len()) as u64;
    // Each order has exactly one jump depth. Reserve at least half of
    // the candidate ceiling for the other members and directory.
    if orders * cost > CANDIDATE_WORK / 2 {
        return Ok(false);
    }
    let mut order = [0; 4];
    for tail in tails {
        order[count - 1] = tail;
        for &head in &heads {
            order[0] = head;
            for mut index in 0..middle {
                s.spend(96 + (stage.root * count) as u64)?;
                for slot in &mut order[1..count - 1] {
                    *slot = (index % offsets.len()) as u8;
                    index /= offsets.len();
                }
                // Path::jump rejects reused units, even across earlier members.
                if let Some(joined) =
                    mapping(s, path, first, &offsets, order[..count].iter().copied())
                    && joined.runs.len() == stage.root + depth as usize
                {
                    stage.test(s, &joined, pending)?;
                    if s.ambiguous {
                        return Ok(true);
                    }
                }
            }
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Cancel;

    #[test]
    fn pools_stay_within_the_order_limits() {
        for (count, &slots) in POOL.iter().enumerate().skip(1) {
            assert!(slots <= u8::MAX as usize);
            let orders = |n| (slots - n + 1..=slots).product::<usize>();
            assert!(orders(count) <= 3_628_800);
            assert!(orders(count.div_ceil(2)) <= 30_240);
            if count <= 3 {
                assert!(slots as u64 >= 2 * MAX_GAP_BLOCKS + count as u64 - 1);
            }
        }
    }

    #[test]
    fn half_orders_share_the_search_budget_and_stop_on_cancellation() -> io::Result<()> {
        let file = tempfile::tempfile()?;
        let rows = vec![vec![Some(0); MAX_UNITS]; MAX_UNITS / 2];
        for stop in [false, true] {
            let cancel = Cancel::default();
            let raw = View::new(&file, 0, 0, &cancel)?;
            let budget = AtomicU64::new(96 * 6);
            let mut search = Search::new("png", &raw, 0, 512, 0, &budget)?;
            let mut visited = 0;
            let err = enumerate(&mut search, &rows, Half::default(), &mut |_, half| {
                assert_eq!(half.slots().len(), 5);
                visited += 1;
                if stop {
                    cancel.cancel();
                }
                Ok(())
            })
            .unwrap_err();
            assert_eq!(visited, 1);
            if stop {
                assert_eq!(err.to_string(), "cancelled");
            } else {
                assert!(err.get_ref().is_some_and(|e| e.is::<BudgetExceeded>()));
            }
        }
        Ok(())
    }
}
