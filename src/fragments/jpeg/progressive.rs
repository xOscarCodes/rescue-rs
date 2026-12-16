//! Progressive Huffman DCT (ITU-T T.81, annex G). AC refinements emit
//! correction bits for previously nonzero coefficients. We need their
//! positions in zigzag order, but neither their signs nor magnitudes.
use super::*;
use std::rc::Rc;

const MAX_BLOCKS: u64 = 1 << 20;
const PAGE: usize = 512;
const UNSEEN: u8 = u8::MAX;

// Share the prefix across single-jump trials. Changing a coefficient
// copies at most one page and the component's page index. Pages begin
// as references to a common zero page even for very large dimensions.
#[derive(Clone)]
struct Masks(Rc<Vec<Rc<[u64; PAGE]>>>);

impl Masks {
    fn get(&self, index: usize) -> u64 {
        self.0[index / PAGE][index % PAGE]
    }

    fn set(&mut self, index: usize, value: u64) {
        let pages = Rc::make_mut(&mut self.0);
        Rc::make_mut(&mut pages[index / PAGE])[index % PAGE] = value;
    }
}

#[derive(Clone, Copy, Default)]
struct Selector {
    index: usize,
    count: u8,
    table: usize,
}

#[derive(Clone)]
struct Scan {
    frame: Header,
    // Lowest transmitted bit for each component and spectral position.
    precision: [[u8; 64]; 4],
    order: [Selector; 4],
    num: usize,
    total: u64,
    blocks_per_mcu: u64,
    start: u8,
    end: u8,
    low: u8,
    refine: bool,
}

impl Scan {
    fn new(frame: Header) -> Self {
        Self {
            frame,
            precision: [[UNSEEN; 64]; 4],
            order: [Selector::default(); 4],
            num: 0,
            total: 0,
            blocks_per_mcu: 0,
            start: 0,
            end: 0,
            low: 0,
            refine: false,
        }
    }

    fn parse(&mut self, r: &mut Input<'_>) -> Result<()> {
        let h = &self.frame;
        self.num = usize::from(r.byte()?);
        require((1..=h.num).contains(&self.num))?;
        let mut pairs = [0; 4];
        for (i, pair) in pairs[..self.num].iter_mut().enumerate() {
            let id = r.byte()?;
            let index = h.components[..h.num]
                .iter()
                .position(|c| c.id == id)
                .ok_or(Error::Syntax)?;
            require(self.order[..i].iter().all(|s| s.index != index))?;
            let c = h.components[index];
            if !h.quant[c.quant as usize] {
                // An abbreviated image can rely on external tables.
                return Err(Error::Unsupported);
            }
            *pair = r.byte()?;
            self.order[i] = Selector {
                index,
                count: if self.num == 1 { 1 } else { c.count },
                table: 0,
            };
        }
        self.blocks_per_mcu = self.order[..self.num]
            .iter()
            .map(|c| u64::from(c.count))
            .sum();
        require(self.blocks_per_mcu <= 10)?;
        self.start = r.byte()?;
        self.end = r.byte()?;
        let approx = r.byte()?;
        let high = approx >> 4;
        self.low = approx & 15;
        self.refine = high != 0;
        require(r.pos == h.scan_end && self.low <= 13 && high <= 13)?;
        require(!self.refine || high == self.low + 1)?;
        let dc = self.start == 0;
        if dc {
            require(self.end == 0)?;
        } else {
            require(self.num == 1 && self.start <= self.end && self.end < 64)?;
        }
        self.total = if self.num == 1 {
            h.components[self.order[0].index].blocks
        } else {
            h.total
        };
        for (sel, pair) in self.order[..self.num].iter_mut().zip(pairs) {
            let bits = &mut self.precision[sel.index];
            if dc {
                // DC refinement has no Huffman code.
                require(pair & 15 == 0)?;
                sel.table = usize::from(pair >> 4);
                require(sel.table < 4)?;
                if !self.refine && h.dc[sel.table].symbols.is_empty() {
                    return Err(Error::Unsupported);
                }
            } else {
                require(bits[0] != UNSEEN && pair < 4)?;
                sel.table = usize::from(pair);
                require(!h.ac[sel.table].symbols.is_empty())?;
            }
            let band = &mut bits[self.start as usize..=self.end as usize];
            let previous = if self.refine { high } else { UNSEEN };
            require(band.iter().all(|&b| b == previous))?;
            band.fill(self.low);
        }
        Ok(())
    }

    fn complete(&self) -> bool {
        self.precision[..self.frame.num]
            .iter()
            .flatten()
            .all(|&b| b == 0)
    }

    fn dc(&self, state: &mut State, r: &mut Input<'_>) -> Result<()> {
        for sel in &self.order[..self.num] {
            for _ in 0..sel.count {
                if self.refine {
                    state.bits.bit(r)?;
                } else {
                    state.dc_first(r, &self.frame.dc[sel.table], sel.index, self.low)?;
                }
            }
        }
        Ok(())
    }

    fn ac(&self, r: &mut Input<'_>, bits: &mut Bits, eob: &mut u32, mut mask: u64) -> Result<u64> {
        let table = &self.frame.ac[self.order[0].table];
        let mut k = self.start;
        while k <= self.end && *eob == 0 {
            let code = table.decode(r, bits)?;
            let (run, size) = (code >> 4, code & 15);
            if size == 0 && run < 15 {
                *eob = (1 << run) + bits.take(r, run)? as u32;
                break;
            }
            require(size + self.low <= 10 || size == 0)?;
            require(!self.refine || size <= 1)?;
            // A new coefficient's magnitude (one sign bit in refinement)
            // precedes the correction bits for the skipped positions.
            bits.take(r, size)?;
            // ZRL consumes exactly 16 still-zero positions. Otherwise the
            // last zero is where this newly significant coefficient goes.
            let mut zeros = run + 1;
            while zeros != 0 {
                require(k <= self.end)?;
                let bit = 1u64 << k;
                if mask & bit != 0 {
                    bits.bit(r)?;
                } else {
                    zeros -= 1;
                    if zeros == 0 && size != 0 {
                        mask |= bit;
                    }
                }
                k += 1;
            }
        }
        if *eob != 0 {
            if self.refine {
                // EOBRUN suppresses new coefficients only. Corrections
                // still follow for the remaining nonzeros in this band.
                let band = (u64::MAX << k) & (u64::MAX >> (63 - self.end));
                for _ in 0..(mask & band).count_ones() {
                    bits.bit(r)?;
                }
            }
            *eob -= 1;
        }
        Ok(mask)
    }
}

#[derive(Clone)]
pub(super) struct Decoder {
    scan: Rc<Scan>,
    masks: [Masks; 4],
    state: State,
    eob: u32,
}

impl Decoder {
    pub(super) fn new(s: &Search<'_>, h: &Header, r: &mut Input<'_>) -> Result<Self> {
        let blocks = h.components.iter().map(|c| c.blocks).sum::<u64>();
        if blocks > MAX_BLOCKS {
            return Err(Error::Unsupported);
        }
        let mut scan = Scan::new(h.clone());
        scan.parse(r)?;
        s.spend(8 * blocks)?;
        let zero = Rc::new([0; PAGE]);
        let masks = h.components.map(|c| {
            let pages = (c.blocks as usize).div_ceil(PAGE);
            Masks(Rc::new(vec![zero.clone(); pages]))
        });
        Ok(Self {
            scan: Rc::new(scan),
            masks,
            state: State::default(),
            eob: 0,
        })
    }

    pub(super) fn pos(&self) -> u64 {
        self.state.pos
    }

    fn unit(&mut self, r: &mut Input<'_>) -> Result<()> {
        let scan = &self.scan;
        let state = &mut self.state;
        let interval = scan.frame.restart;
        if interval > 0 && state.mcu.is_multiple_of(interval) {
            require(self.eob == 0)?;
        }
        state.restart(&scan.frame, r)?;
        if scan.start == 0 {
            scan.dc(state, r)?;
        } else {
            let masks = &mut self.masks[scan.order[0].index];
            let index = state.mcu as usize;
            let old = masks.get(index);
            let new = scan.ac(r, &mut state.bits, &mut self.eob, old)?;
            if new != old {
                masks.set(index, new);
            }
        }
        state.mcu += 1;
        Ok(())
    }

    pub(super) fn decode(
        mut self,
        s: &Search<'_>,
        r: &mut Input<'_>,
        mut checkpoints: Option<&mut VecDeque<Self>>,
    ) -> Result<u64> {
        loop {
            let total = self.scan.total;
            let mut charged = self.state.mcu;
            while self.state.mcu < total {
                if self.state.mcu == charged {
                    let count = (total - charged).min(64);
                    s.spend(16 * self.scan.blocks_per_mcu * count)?;
                    charged += count;
                }
                // Snapshot once per allocation unit, including the scan
                // script, table versions, EOB run, bit and predictor state.
                if let Some(log) = &mut checkpoints
                    && log
                        .back()
                        .is_none_or(|cp| cp.pos().div_ceil(s.block) != r.pos.div_ceil(s.block))
                {
                    if self.scan.start != 0 {
                        // A write after this point can copy the page index.
                        let component = self.scan.order[0].index;
                        s.spend(self.masks[component].0.len() as u64)?;
                    }
                    self.state.pos = r.pos;
                    log.push_back(self.clone());
                    if log.len() > LOOKBACK as usize + 2 {
                        log.pop_front();
                    }
                }
                self.unit(r)?;
            }
            require(self.eob == 0)?;
            self.state.bits.finish()?;
            let scan = Rc::make_mut(&mut self.scan);
            if !scan.frame.next_scan(r)? {
                require(
                    scan.precision[..scan.frame.num]
                        .iter()
                        .all(|b| b[0] != UNSEEN),
                )?;
                if !scan.complete() {
                    // An intentionally reduced-precision image can be a
                    // valid contiguous photo. It is weak splice evidence.
                    return Err(Error::Unsupported);
                }
                return Ok(r.pos);
            }
            scan.parse(r)?;
            self.state = State::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cancel, ImageSource};

    #[test]
    fn cached_entropy_cannot_bypass_work_limit_or_cancel() -> io::Result<()> {
        struct Source<'a> {
            data: &'a [u8],
            cancel: Option<&'a Cancel>,
        }
        impl ImageSource for Source<'_> {
            fn read_chunk(&self, offset: u64, dst: &mut [u8]) -> io::Result<usize> {
                assert_eq!(offset, 0);
                if let Some(cancel) = self.cancel {
                    cancel.cancel();
                }
                dst.copy_from_slice(self.data);
                Ok(dst.len())
            }
        }
        // A 1024x8 grayscale DC scan. Each of its 128 blocks uses one bit.
        let mut data = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0];
        data.extend([1; 64]);
        data.extend([0xff, 0xc2, 0, 11, 8, 0, 8, 4, 0, 1, 1, 0x11, 0]);
        data.extend([0xff, 0xc4, 0, 20, 0, 1]);
        data.extend([0; 16]);
        data.extend([0xff, 0xda, 0, 8, 1, 1, 0, 0, 0, 0]);
        let entropy = data.len() as u64;
        data.extend([0; 16]);
        data.extend([0xff, 0xd9]);
        for stop in [false, true] {
            let cancel = Cancel::default();
            let source = Source {
                data: &data,
                cancel: stop.then_some(&cancel),
            };
            let raw = View::new(&source, 0, data.len() as u64, &cancel)?;
            // Enough for one buffer, the masks and the first 64 MCUs.
            // The next MCU must check the budget without another read.
            let budget = AtomicU64::new(raw.len() + 8 * 128 + 16 * 64);
            let s = Search::new("jpg", &raw, 0, 512, raw.len(), &budget)?;
            let mut r = Input::new(&s.image, 0);
            let Err(Error::Io(e)) = super::decode(&s, &mut Header::default(), &mut r, None, None)
            else {
                panic!("expected interruption");
            };
            if stop {
                assert_eq!(e.to_string(), "cancelled");
                assert_eq!(r.pos, entropy);
            } else {
                assert!(
                    e.get_ref()
                        .is_some_and(|cause| cause.is::<BudgetExceeded>())
                );
                assert_eq!(r.pos, entropy + 8);
            }
        }
        Ok(())
    }
}
