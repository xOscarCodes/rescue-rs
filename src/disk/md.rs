//! Linux software RAID member labels. Layouts and superblock placements
//! follow TestDisk md.h/md.c and Linux raid/md_p.h. All MD sector fields
//! use 512 bytes regardless of the logical sector size supplied to inspect.
use super::{
    Partition, View, io, le16, le32, le64,
    legacy::{Probes, be16, be32, be64, text},
};

const MAGIC: u32 = 0xa92b4efc;
const BLOCK: usize = 4096;
const RESERVED: u64 = 65536;

pub(super) struct Member {
    pub delta: u64,
    pub size: u64,
    pub fs: &'static str,
    pub name: String,
}

// The checksum sums words as if the checksum field contained zero, then
// folds the carry once. An odd role count leaves one more half word.
fn checksum(s: &[u8], field: usize, big: bool) -> bool {
    let word = if big { be32 } else { le32 };
    let expected = word(s, field);
    let (words, rest) = s.as_chunks::<4>();
    let mut sum: u64 = words.iter().map(|w| word(w, 0) as u64).sum();
    sum -= expected as u64;
    if !rest.is_empty() {
        sum += if big { be16(rest, 0) } else { le16(rest, 0) } as u64;
    }
    (sum + (sum >> 32)) as u32 == expected
}

fn member(b: &[u8], budget: &mut Probes, tail090: Option<u64>) -> Option<Member> {
    let s = b.get(..BLOCK)?;
    let big = if le32(s, 0) == MAGIC {
        false
    } else if be32(s, 0) == MAGIC {
        true
    } else {
        return None;
    };
    let word = if big { be32 } else { le32 };
    let wide = if big { be64 } else { le64 };
    match word(s, 4) {
        0 => {
            // 0.90 records the used size in KiB. A partition can be larger
            // than its used portion. Without a table we can infer only the
            // tightly packed case, where the used size ends at the label.
            let used = word(s, 32) as u64 * 1024;
            let delta = tail090.unwrap_or(used);
            if word(s, 8) != 90
                || used == 0
                || used > delta
                || !delta.is_multiple_of(RESERVED)
                || !(1..=27).contains(&word(s, 36))
                || !(1..=27).contains(&word(s, 40))
                || !budget.allow(BLOCK)
                || !checksum(s, 152, big)
            {
                return None;
            }
            Some(Member {
                delta,
                size: delta.checked_add(RESERVED)?,
                fs: "Linux MD 0.90",
                name: format!("md{}", word(s, 44)),
            })
        }
        1 => {
            let used = wide(s, 80);
            let first = wide(s, 128);
            let available = wide(s, 136);
            let end = first.checked_add(available)?;
            let at = wide(s, 144);
            let roles = word(s, 220);
            if word(s, 12) != 0
                || used == 0
                || used > available
                || !(1..=1920).contains(&word(s, 92))
                || !(1..=1920).contains(&roles)
                || word(s, 160) >= roles
            {
                return None;
            }
            // The 1.x minor version follows from super_offset. Report the
            // component range, never the combined size of the array.
            let (fs, sectors) = match at {
                0 if end >= 8 => ("Linux MD 1.1", end),
                8 if first >= 16 => ("Linux MD 1.2", end),
                n if n >= 16 && n.is_multiple_of(8) && end <= n => {
                    ("Linux MD 1.0", n.checked_add(16)?)
                }
                _ => return None,
            };
            let bytes = 256 + 2 * roles as usize;
            if !budget.allow(bytes) || !checksum(&s[..bytes], 216, big) {
                return None;
            }
            Some(Member {
                delta: at.checked_mul(512)?,
                size: sectors.checked_mul(512)?,
                fs,
                name: text(&s[32..64]),
            })
        }
        _ => None,
    }
}

pub(super) fn scan(b: &[u8], budget: &mut Probes) -> Option<Member> {
    member(b, budget, None)
}

// Prefer a checksummed outer MD container to a filesystem at the start
// of an individual mirror. Limit all reads to the current table entry.
pub(super) fn partition(
    view: &View<'_>,
    p: &Partition,
    head: &[u8],
    budget: &mut Probes,
) -> io::Result<Option<Member>> {
    for at in [0, BLOCK] {
        if let Some(b) = head.get(at..at + BLOCK)
            && let Some(m) = scan(b, budget)
            && m.delta == at as u64
        {
            return Ok(Some(m));
        }
    }
    let mut block = [0; BLOCK];
    for (unit, reserve, fs) in [
        (RESERVED, RESERVED, "Linux MD 0.90"),
        (4096, 8192, "Linux MD 1.0"),
    ] {
        let Some(at) = (p.size / unit * unit).checked_sub(reserve) else {
            continue;
        };
        if at < unit {
            continue;
        }
        view.read_at(p.offset + at, &mut block)?;
        if let Some(m) = member(&block, budget, Some(at))
            && m.fs == fs
            && m.delta == at
        {
            return Ok(Some(m));
        }
    }
    Ok(None)
}
