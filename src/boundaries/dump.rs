//! Uncompressed Linux dump volumes using the BSD NFS_MAGIC layout.
use crate::View;
use std::io;

type Block = [u8; 1024];
const TAPE: u32 = 1;
const INODE: u32 = 2;
const BITS: u32 = 3;
const ADDR: u32 = 4;
const END: u32 = 5;
const CLRI: u32 = 6;

fn word(b: &Block, at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn checksum(b: &Block) -> u32 {
    b.as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_le_bytes)
        .fold(0, u32::wrapping_add)
}

// Linux dump's get_s_addr_length encodes runs of data or holes. Older
// address lists containing only 0 and 1 are the single-block subset.
fn stored_blocks(mut addresses: &[u8]) -> Option<u64> {
    let mut total = 0;
    while let Some((&byte, rest)) = addresses.split_first() {
        addresses = rest;
        let mut count = 1 + u64::from((byte >> 1) & 63);
        if byte & 128 != 0 {
            let (&high, rest) = addresses.split_first()?;
            if high == 255 {
                return None;
            }
            count += 64 * (1 + u64::from(high));
            addresses = rest;
        }
        if byte & 1 != 0 {
            total += count;
        }
    }
    Some(total)
}

pub(super) fn boundary(key: &str, v: &View<'_>) -> io::Result<Option<u64>> {
    if key != "dump" {
        return Ok(None);
    }
    let limit = v.len().min((1 << 33) - 1) / 1024;
    let mut b = [0; 1024];
    let mut pos = 0;
    let mut previous = 0;
    let mut date = [0; 8];
    let mut record = 0;
    let mut map_size = 0;
    let mut inode = 0;

    // Limit the read cost even on a long sequence of empty inodes.
    for _ in 0..32768 {
        if pos >= limit {
            return Ok(None);
        }
        v.read_at(pos * 1024, &mut b)?;
        let kind = word(&b, 0);
        let count = u64::from(word(&b, 160));
        let flags = word(&b, 888);
        let ntrec = u64::from(word(&b, 896));
        if word(&b, 24) != 60012
            || word(&b, 12) != 1
            || u64::from(word(&b, 16)) != pos
            || word(&b, 904) != 0
            || flags & 0x80 != 0
            || checksum(&b) != 84446
            || (pos != 0 && (b[4..12] != date || ntrec != record))
        {
            return Ok(None);
        }
        pos += 1;
        match (previous, kind) {
            (0, TAPE) if flags & 1 != 0 && (1..=16383).contains(&ntrec) => {
                date.copy_from_slice(&b[4..12]);
                record = ntrec;
            }
            (TAPE, CLRI) if count > 0 => {
                map_size = count;
                pos += count;
            }
            (CLRI, BITS) if count == map_size => pos += count,
            (BITS | INODE | ADDR, INODE) | (INODE | ADDR, ADDR) => {
                let number = word(&b, 20);
                if number == 0 || (kind == ADDR && number != inode) || count > 512 {
                    return Ok(None);
                }
                inode = number;
                let Some(data) = stored_blocks(&b[164..164 + count as usize]) else {
                    return Ok(None);
                };
                pos += data;
            }
            (INODE | ADDR | END, END) => {
                // The writer fills the entire last record with TS_END,
                // including a full extra record if already aligned.
                if pos.is_multiple_of(record) {
                    return Ok(Some(pos * 1024));
                }
            }
            _ => return Ok(None),
        }
        previous = kind;
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cancel, ImageSource};
    use std::sync::atomic::AtomicU64;

    struct Image<'a>(&'a [u8]);
    impl ImageSource for Image<'_> {
        fn read_chunk(&self, pos: u64, dst: &mut [u8]) -> io::Result<usize> {
            dst.copy_from_slice(&self.0[pos as usize..][..dst.len()]);
            Ok(dst.len())
        }
    }

    fn check(data: &[u8]) -> Option<u64> {
        let image = Image(data);
        let cancel = Cancel::default();
        let v = View::new(&image, 0, data.len() as u64, &cancel).unwrap();
        boundary("dump", &v).unwrap()
    }

    fn header(pos: u32, kind: u32, addresses: &[u8]) -> Block {
        let mut b = [0; 1024];
        for (at, n) in [
            (0, kind),
            (4, 123),
            (12, 1),
            (16, pos),
            (20, 2),
            (24, 60012),
            (160, addresses.len() as u32),
            (888, 2 + u32::from(pos == 0)),
            (896, 6),
        ] {
            b[at..at + 4].copy_from_slice(&n.to_le_bytes());
        }
        b[164..164 + addresses.len()].copy_from_slice(addresses);
        let sum = 84446u32.wrapping_sub(checksum(&b));
        b[28..32].copy_from_slice(&sum.to_le_bytes());
        b
    }

    fn archive() -> Vec<u8> {
        [
            header(0, TAPE, &[0]),
            header(1, CLRI, &[0]),
            [0; 1024],
            header(3, BITS, &[0]),
            [0; 1024],
            header(5, INODE, &[254, 46, 3]), // 3072 holes, 2 stored blocks
            header(6, END, &[]),
            [0; 1024], // payload posing as an end marker
            header(8, ADDR, &[0, 1]),
            [0; 1024],
            header(10, END, &[]),
            header(11, END, &[]),
        ]
        .concat()
    }

    #[test]
    fn exact_record_and_truncated_tail() {
        let mut data = archive();
        let len = data.len();
        assert_eq!(check(&data), Some(len as u64));
        for end in (0..len).step_by(1024).chain([len - 1]) {
            assert_eq!(check(&data[..end]), None);
        }
        data.extend(archive());
        assert_eq!(check(&data), Some(len as u64));
    }

    #[test]
    fn verify_every_control_block() {
        for pos in [0, 1, 3, 5, 8, 10, 11] {
            let mut data = archive();
            data[pos * 1024 + 98] ^= 1;
            assert_eq!(check(&data), None);
        }
        for (pos, replacement) in [
            (3, header(3, BITS, &[0, 0])),
            (5, header(5, INODE, &[128])),
            (8, header(9, ADDR, &[1])),
            (10, header(10, TAPE, &[])),
            (11, header(11, INODE, &[])),
        ] {
            let mut data = archive();
            data[pos * 1024..][..1024].copy_from_slice(&replacement);
            assert_eq!(check(&data), None);
        }
        assert_eq!(stored_blocks(&[129, 254]), Some(16321));
        assert_eq!(stored_blocks(&[129, 255]), None);
    }

    #[test]
    fn only_read_control_blocks() {
        let data = archive();
        let image = Image(&data);
        let cancel = Cancel::default();
        let budget = AtomicU64::new(7 * 1024);
        let v = View::new(&image, 0, data.len() as u64, &cancel)
            .unwrap()
            .with_probe_budget(&budget);
        assert_eq!(boundary("dump", &v).unwrap(), Some(12 * 1024));
        assert!(boundary("dump", &v).is_err());
    }

    #[test]
    fn unsupported_and_inconsistent_tapes() {
        let mut data = archive();
        for (pos, offset, value) in [
            (0, 888, 131u32), // compressed
            (0, 896, 0),      // no record geometry
            (0, 24, 60011),   // old layout
            (1, 160, u32::MAX),
            (5, 160, 513),
            (8, 20, 3),   // continuation of a different inode
            (10, 4, 124), // different dump date
            (11, 896, 12),
        ] {
            let b: &mut Block = (&mut data[pos * 1024..][..1024]).try_into().unwrap();
            let original = *b;
            b[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            b[28..32].fill(0);
            let sum = 84446u32.wrapping_sub(checksum(b));
            b[28..32].copy_from_slice(&sum.to_le_bytes());
            assert_eq!(check(&data), None);
            data[pos * 1024..][..1024].copy_from_slice(&original);
        }
    }
}
