//! Follow the leaf links so catalog collation and HFSX case sensitivity need
//! no host-specific Unicode tables. Never visit records in free node space.
use super::{DATA, Fork, Overflow, RESOURCE, View, bad, be16, be32, unsupported};
use std::io;

pub(super) fn overflow(image: &View<'_>, fork: &Fork) -> io::Result<Overflow> {
    let mut records = Overflow::new();
    if fork.size != 0 {
        leaves(image, fork, |r| {
            if r.len() != 76 || be16(r, 0) != 10 || !matches!(r[2], DATA | RESOURCE) || r[3] != 0 {
                return Err(bad("invalid HFS+ extent key or length"));
            }
            let key = (be32(r, 4), r[2], be32(r, 8));
            if records.len() == 262_144 {
                return Err(unsupported("HFS+ extent tree record limit exceeded"));
            }
            if records.insert(key, r[12..].try_into().unwrap()).is_some() {
                return Err(bad("duplicate HFS+ extent key"));
            }
            Ok(())
        })?;
    }
    Ok(records)
}

pub(super) fn leaves(
    image: &View<'_>,
    fork: &Fork,
    mut record: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let mut h = [0; 120];
    fork.read(image, 0, &mut h)?;
    let mut remaining = be32(&h, 20);
    let mut leaf = be32(&h, 24);
    let last = be32(&h, 28);
    let size = be16(&h, 32) as usize;
    let total = be32(&h, 36);
    if h[8] != 1
        || h[9] != 0
        || be16(&h, 10) != 3
        || !(512..=32768).contains(&size)
        || !size.is_power_of_two()
        || total == 0
        || total as u64 * size as u64 > fork.size
        || last >= total
        || (remaining == 0) != (last == 0)
    {
        return Err(bad("invalid HFS+ B-tree header"));
    }
    if remaining > 4_000_000 {
        return Err(unsupported("HFS+ B-tree record limit exceeded"));
    }
    let mut previous = 0;
    let mut node = vec![0u8; size];
    let mut bytes = 0u64;
    while leaf != 0 {
        if leaf >= total || remaining == 0 {
            return Err(bad("invalid HFS+ leaf link"));
        }
        bytes += size as u64;
        if bytes > 2 << 30 {
            return Err(unsupported("HFS+ B-tree traversal limit exceeded"));
        }
        fork.read(image, leaf as u64 * size as u64, &mut node)?;
        let count = be16(&node, 10) as usize;
        let table = (count + 1) * 2;
        // Each leaf consumes at least one of the declared records. The first
        // leaf has no predecessor, so no cycle can have valid backward links.
        if node[8] != 0xff
            || node[9] != 1
            || be32(&node, 4) != previous
            || count == 0
            || count as u32 > remaining
            || table + 14 > size
            || be16(&node, size - 2) != 14
        {
            return Err(bad("invalid HFS+ B-tree leaf"));
        }
        let mut start = 14;
        for i in 0..count {
            let end = be16(&node, size - 4 - 2 * i) as usize;
            if end <= start || end > size - table || !end.is_multiple_of(2) {
                return Err(bad("invalid HFS+ record offsets"));
            }
            record(&node[start..end])?;
            start = end;
        }
        remaining -= count as u32;
        previous = leaf;
        leaf = be32(&node, 0);
    }
    if previous != last || remaining != 0 {
        return Err(bad("incomplete HFS+ B-tree leaf chain"));
    }
    Ok(())
}
