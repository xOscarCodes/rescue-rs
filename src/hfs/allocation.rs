//! HFS+ numbers bits in each allocation byte from most to least significant.
use super::{Fork, View, bad};
use std::{io, ops::Range};

const PAGE: u64 = 8192;
pub(super) struct Bitmap {
    fork: Fork,
    bs: u64,
    blocks: u64,
    page: Vec<u8>,
    offset: Option<u64>,
    budget: u64,
}

impl Bitmap {
    pub(super) fn new(fork: Fork, bs: u64, blocks: u32) -> io::Result<Self> {
        let blocks = blocks as u64;
        if fork.size < blocks.div_ceil(8) {
            return Err(bad("short HFS+ allocation bitmap"));
        }
        Ok(Self {
            fork,
            bs,
            blocks,
            page: vec![0; PAGE as usize],
            offset: None,
            budget: 16 << 30,
        })
    }

    fn page(&mut self, image: &View<'_>, offset: u64) -> io::Result<&[u8]> {
        if image.cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        let n = (self.blocks.div_ceil(8) - offset).min(PAGE) as usize;
        // Bound rechecks and disk reads on malformed volumes that repeatedly
        // point huge file forks at the same blocks.
        self.budget = self
            .budget
            .checked_sub(n as u64)
            .ok_or_else(|| io::Error::other("HFS+ allocation check limit exceeded"))?;
        if self.offset != Some(offset) {
            self.fork.read(image, offset, &mut self.page[..n])?;
            self.offset = Some(offset);
        }
        Ok(&self.page[..n])
    }

    pub(super) fn allocated(&mut self, image: &View<'_>, bytes: &Range<u64>) -> io::Result<bool> {
        let mut bit = bytes.start / self.bs;
        let end = bytes.end / self.bs;
        while bit < end {
            let offset = bit / 8 / PAGE * PAGE;
            let page = self.page(image, offset)?;
            let limit = end.min((offset + page.len() as u64) * 8);
            while bit < limit {
                let byte = page[(bit / 8 - offset) as usize];
                let take = (8 - bit % 8).min(limit - bit);
                let mask = (0xffu8 >> (bit % 8)) & (0xffu8 << (8 - take - bit % 8));
                if byte & mask != mask {
                    return Ok(false);
                }
                bit += take;
            }
        }
        Ok(true)
    }

    pub(super) fn free_ranges(
        &mut self,
        image: &View<'_>,
        base: u64,
        expected: u32,
        mut visit: impl FnMut(u64, u64) -> io::Result<()>,
    ) -> io::Result<()> {
        let blocks = self.blocks;
        let bs = self.bs;
        let bytes = blocks.div_ceil(8);
        // Check the advertised free count before emitting any free runs.
        // Ignore padding bits and unused space in the allocation file.
        let mut free = 0u64;
        for offset in (0..bytes).step_by(PAGE as usize) {
            let page = self.page(image, offset)?;
            free += page.iter().map(|b| b.count_zeros() as u64).sum::<u64>();
            if offset + page.len() as u64 == bytes && !blocks.is_multiple_of(8) {
                let padding = 0xffu8 >> (blocks % 8);
                let last = page[page.len() - 1];
                free -= (!last & padding).count_ones() as u64;
            }
        }
        if free != expected as u64 {
            return Err(bad("inconsistent HFS+ free block count"));
        }
        let mut start = None;
        for offset in (0..bytes).step_by(PAGE as usize) {
            for (i, &byte) in self.page(image, offset)?.iter().enumerate() {
                let first = (offset + i as u64) * 8;
                if byte == 0 {
                    start.get_or_insert(first);
                    continue;
                }
                if byte == 0xff && start.is_none() {
                    continue;
                }
                for j in 0..8.min(blocks - first) {
                    let bit = first + j;
                    if byte & (0x80 >> j) == 0 {
                        start.get_or_insert(bit);
                    } else if let Some(begin) = start.take() {
                        visit(base + begin * bs, (bit - begin) * bs)?;
                        if image.cancelled() {
                            return Err(io::Error::other("cancelled"));
                        }
                    }
                }
            }
        }
        if let Some(begin) = start {
            visit(base + begin * bs, (blocks - begin) * bs)?;
        }
        Ok(())
    }
}
