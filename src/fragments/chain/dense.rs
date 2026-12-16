//! Meet in the middle for a checksum record shuffled across nearby units.
//! A CRC-32 contributes independently at each fixed logical position:
//! CRC(A || B) = shift(CRC(A), len(B)) XOR CRC(B). Fold the expected CRC
//! into the last slot and the fixed prefix into the first half. A complete
//! mapping must give the same value on each side of the join.
use super::*;

// At most 10P5 = 30,240 entries on either side, even with physical slack.
const SLOTS: usize = 10;

#[derive(Default, Clone, Copy)]
struct Half {
    crc: u32,
    used: u16,
    // Four bits per physical slot, in logical order.
    order: u64,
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
        let bit = 1 << i;
        if half.used & bit == 0
            && let Some(crc) = weight
        {
            let next = Half {
                crc: half.crc ^ crc,
                used: half.used | bit,
                order: (half.order << 4) | i as u64,
            };
            enumerate(s, rest, next, visit)?;
            if s.ambiguous {
                break;
            }
        }
    }
    Ok(())
}

// Reserve the verified prefix, including any runs accepted in prior records.
// Keep the ten closest available units, trying the forward side first on ties.
fn neighbors(s: &Search<'_>, path: &Path, first: u64) -> Vec<u64> {
    let start = path.tail().offset + (first - path.split);
    let anchor = start - s.block;
    let mut offsets = Vec::with_capacity(SLOTS);
    for n in 1..=SLOTS as u64 {
        let distance = n * s.block;
        for offset in [anchor.checked_add(distance), anchor.checked_sub(distance)]
            .into_iter()
            .flatten()
        {
            if offset >= s.source.len()
                || (path.tail().offset..start).contains(&offset)
                || path.runs[..path.runs.len() - 1]
                    .iter()
                    .any(|r| (r.offset..r.offset + r.size).contains(&offset))
            {
                continue;
            }
            offsets.push(offset);
            if offsets.len() == SLOTS {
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
    count: usize,
    order: u64,
) -> Option<Path> {
    let mut joined = path.clone();
    for i in 0..count {
        let split = first + i as u64 * s.block;
        if split > joined.len() {
            return None;
        }
        let slot = (order >> (4 * (count - 1 - i))) & 15;
        let offset = offsets[slot as usize];
        let next = joined.tail().offset + (split - joined.split);
        if offset != next {
            // The entire neighborhood spans at most 20 allocation units.
            let delta = i128::from(offset) - i128::from(next);
            joined.jump(s, split, delta as i64)?;
        }
    }
    (joined.runs.len() > path.runs.len()).then_some(joined)
}

pub(super) fn search(
    s: &mut Search<'_>,
    stage: &mut Stage,
    path: &Path,
    pending: &mut VecDeque<(Path, Window)>,
) -> io::Result<()> {
    let Some(table) = &stage.table else {
        return Ok(());
    };
    let b = s.block;
    let first = table.first;
    let check = table.check;
    let trailer = check.crc.size();
    let count = (check.end + trailer - first).div_ceil(b) as usize;
    if !(MAX_DEPTH as usize + 1..=SLOTS).contains(&count) || stage.root + count > MAX_RUNS {
        return Ok(());
    }
    let last_start = first + (count as u64 - 1) * b;
    // Leave trailers split between two units to the normal search.
    let Some(last_bytes) = check.end.checked_sub(last_start) else {
        return Ok(());
    };
    let offsets = neighbors(s, path, first);
    if offsets.len() < count {
        return Ok(());
    }

    // One precomputed CRC contribution per logical row and physical slot.
    // A partial unit can be used only at the end of a record.
    let mut weights = vec![vec![None; offsets.len()]; count];
    for (i, &offset) in offsets.iter().enumerate() {
        let idx = ((offset - table.base) / b) as usize;
        let available = s.source.len() - offset;
        let full = if available >= b {
            let crc = table.prefix[idx + 1] ^ shift(table.prefix[idx], b);
            for (row, weights) in weights[..count - 1].iter_mut().enumerate() {
                let end = first + (row as u64 + 1) * b;
                weights[i] = Some(shift(crc, check.end - end));
            }
            crc
        } else {
            0
        };
        if available >= last_bytes + trailer
            && let Some(expected) = check.crc.expected(s, offset + last_bytes)?
        {
            let crc = if last_bytes == b {
                full
            } else {
                table.tail[idx]
            };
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
            if prefix.used & suffix.used != 0 {
                continue;
            }
            let order = (prefix.order << (4 * right.len())) | suffix.order;
            if let Some(joined) = mapping(s, path, first, &offsets, count, order) {
                stage.test(s, &joined, pending)?;
                if s.ambiguous {
                    break;
                }
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Cancel;

    #[test]
    fn half_orders_share_the_search_budget_and_stop_on_cancellation() -> io::Result<()> {
        let file = tempfile::tempfile()?;
        let rows = vec![vec![Some(0); SLOTS]; SLOTS / 2];
        for stop in [false, true] {
            let cancel = Cancel::default();
            let raw = View::new(&file, 0, 0, &cancel)?;
            let budget = AtomicU64::new(96 * 6);
            let mut search = Search::new("png", &raw, 0, 512, 0, &budget)?;
            let mut visited = 0;
            let err = enumerate(&mut search, &rows, Half::default(), &mut |_, half| {
                assert_eq!(half.used.count_ones(), 5);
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
