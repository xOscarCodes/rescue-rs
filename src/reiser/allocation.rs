//! ReiserFS 3.x superblock and little-endian block bitmaps.
use super::{Cancel, Snapshot, View, bad, invalid, le16, le32, unsupported};
use std::io;

const OLD: u64 = 8192;
const NEW: u64 = 65536;
type Super = [u8; 76];

fn header(v: &View<'_>) -> io::Result<Option<(u64, Super)>> {
    let mut s = [0; 76];
    for pos in [NEW, OLD] {
        if v.len() < pos + s.len() as u64 {
            continue;
        }
        v.read_at(pos, &mut s)?;
        if matches!(&s[52..61], b"ReIsErFs\0" | b"ReIsEr2Fs" | b"ReIsEr3Fs")
            && matches!(le16(&s, 44), 1024 | 2048 | 4096 | 8192)
            && le32(&s, 0) >= 100
            && le32(&s, 8) < le32(&s, 0)
            && le32(&s, 4) <= le32(&s, 0)
        {
            return Ok(Some((pos, s)));
        }
    }
    Ok(None)
}

pub(crate) fn probe(v: &View<'_>) -> io::Result<bool> {
    Ok(header(v)?.is_some())
}

pub(super) struct Volume<'a> {
    pub(super) image: View<'a>,
    pub(super) bs: u64,
    pub(super) root: u32,
    pub(super) level: u16,
    pub(super) available: Vec<u8>,
    first: u32,
    spread: bool,
}

impl<'a> Volume<'a> {
    pub(super) fn open(snapshot: &'a Snapshot, base: u64, cancel: &'a Cancel) -> io::Result<Self> {
        let len = snapshot
            .size
            .checked_sub(base)
            .ok_or_else(|| invalid("volume outside image"))?;
        let (pos, s) = header(&View::new(&snapshot.file, base, len, cancel)?)?
            .ok_or_else(|| bad("missing ReiserFS v3 superblock"))?;
        let bs = u64::from(le16(&s, 44));
        let blocks = u64::from(le32(&s, 0));
        let root = le32(&s, 8);
        let height = le16(&s, 68);
        let pages = blocks.div_ceil(bs * 8);
        let spread = pos == NEW;
        let first_bitmap = pos / bs + 1;
        let journal = first_bitmap + if spread { 1 } else { pages };
        if blocks * bs > len
            || !(2..=7).contains(&height)
            || le16(&s, 70) != u16::try_from(pages).unwrap_or(0)
        {
            return Err(bad("invalid ReiserFS volume geometry"));
        }
        if le16(&s, 50) != 1 || le16(&s, 62) != 0 {
            return Err(unsupported(
                "unclean ReiserFS volume needs journal or repair review",
            ));
        }
        // The journal size excludes its header. ReIsEr3Fs also records the
        // space reserved on this volume if the log was moved off-device.
        let relocated = &s[52..61] == b"ReIsEr3Fs";
        let reserved = if relocated {
            u64::from(le16(&s, 74))
        } else {
            0
        };
        let log_blocks = if le32(&s, 16) != 0 && relocated {
            0
        } else {
            if le32(&s, 16) != 0 || u64::from(le32(&s, 12)) != journal || le32(&s, 20) == 0 {
                return Err(bad("invalid ReiserFS journal location"));
            }
            u64::from(le32(&s, 20)) + 1
        };
        let first = journal + reserved.max(log_blocks);
        if first >= blocks || (spread && first > bs * 8) || u64::from(root) < first {
            return Err(bad("invalid ReiserFS journal or root block"));
        }
        let image = View::new(&snapshot.file, base, blocks * bs, cancel)?;
        let bytes = blocks.div_ceil(8) as usize;
        if bytes > 128 << 20 {
            return Err(unsupported("ReiserFS allocation map exceeds memory limit"));
        }
        let mut available = Vec::with_capacity(bytes);
        let mut free = 0u64;
        for page in 0..pages {
            let block = if !spread || page == 0 {
                first_bitmap + page
            } else {
                page * bs * 8
            };
            let start = available.len();
            available.resize(bytes.min(start + bs as usize), 0);
            let data = &mut available[start..];
            image.read_at(block * bs, data)?;
            if page + 1 == pages && !blocks.is_multiple_of(8) {
                // Discard padding beyond the last addressable block.
                *data.last_mut().unwrap() |= 0xff << (blocks % 8);
            }
            if page > 0 && spread && data[0] & 1 == 0 {
                return Err(bad("unallocated ReiserFS bitmap"));
            }
            free += data.iter().map(|b| u64::from(b.count_zeros())).sum::<u64>();
        }
        let allocated = |n: u64| available[(n / 8) as usize] & (1 << (n % 8)) != 0;
        if free != u64::from(le32(&s, 4)) || !(0..first).all(allocated) || !allocated(root.into()) {
            return Err(bad("inconsistent ReiserFS allocation bitmap"));
        }
        Ok(Self {
            image,
            bs,
            root,
            level: height - 1,
            available,
            first: first as u32,
            spread,
        })
    }

    // Leaf data pointers, internal nodes and leaves share the same namespace.
    // Consume the bit once to reject duplicate ownership, cycles and aliases.
    pub(super) fn claim(&mut self, block: u32) -> io::Result<u64> {
        let pos = u64::from(block) * self.bs;
        if block < self.first
            || pos >= self.image.len()
            || (self.spread && u64::from(block).is_multiple_of(self.bs * 8))
        {
            return Err(bad("invalid or reserved ReiserFS block"));
        }
        let byte = &mut self.available[block as usize / 8];
        let mask = 1 << (block % 8);
        if *byte & mask == 0 {
            return Err(bad("ReiserFS block is free or already referenced"));
        }
        *byte &= !mask;
        Ok(pos)
    }
}
