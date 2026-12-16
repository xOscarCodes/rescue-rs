//! Sparse ext probes from TestDisk ext2_sbn.c. This command has a small,
//! fixed probe set even if a damaged primary gives us no usable geometry.
use super::Event;
use crate::{View, ext};
use serde::Serialize;
use std::{collections::BTreeSet, io};

#[derive(Debug, Serialize)]
pub struct SuperblockHit {
    /// TestDisk logs partition-relative sectors in 512-byte units.
    pub sector: u64,
    #[serde(flatten)]
    pub record: ext::Superblock,
}

fn offsets(length: u64) -> BTreeSet<u64> {
    let Some(last) = length.checked_sub(1024) else {
        return BTreeSet::new();
    };
    let mut probes = BTreeSet::from([0]);
    for bs in [1024u64, 2048, 4096, 65536] {
        if bs > last {
            break;
        }
        probes.insert(bs);
        let start = if bs == 1024 { 1024 } else { 0 };
        let stride = 8 * bs * bs;
        for factor in [3, 5, 7] {
            let mut group = 1;
            // The smallest stride is 8 MiB, so group * factor always fits.
            while group <= (last - start) / stride {
                probes.insert(start + group * stride);
                group *= factor;
            }
        }
    }
    probes
}

pub(super) fn search(
    view: &View<'_>,
    base: u64,
    mut visit: impl FnMut(Event) -> io::Result<()>,
) -> io::Result<u64> {
    let mut found = 0;
    for at in offsets(view.len()) {
        if let Some(record) = ext::superblock_at(view, base, at)? {
            visit(Event::Superblock(SuperblockHit {
                sector: at / 512,
                record,
            }))?;
            found += 1;
            if found == 10 {
                break;
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_search_bounds_and_order() {
        assert!(offsets(1023).is_empty());
        let at = (40 << 20) + 1024;
        assert!(!offsets(at + 1023).contains(&at));
        assert_eq!(
            offsets(at + 1024).into_iter().collect::<Vec<_>>(),
            [
                0,
                1024,
                2048,
                4096,
                65536,
                (8 << 20) + 1024,
                (24 << 20) + 1024,
                32 << 20,
                at
            ]
        );
        let probes = offsets(u64::MAX);
        assert!(probes.len() < 256);
        assert!(probes.contains(&(7 * (32 << 30))));
        assert!(probes.contains(&(81 * (128 << 20))));
    }
}
