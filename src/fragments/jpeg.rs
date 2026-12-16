//! A JPEG marker walk alone permits arbitrary sectors in a scan. For a
//! splice, require one complete sequential 8-bit Huffman scan: decode DC
//! predictors, AC runs and restart intervals through the expected last MCU.
//! No inverse transform or pixel allocation is needed.
use super::*;
use std::collections::VecDeque;

const LOOKBACK: u64 = 8;

enum Error {
    Syntax,
    Unsupported,
    Io(io::Error),
}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
type Result<T> = std::result::Result<T, Error>;
fn require(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(Error::Syntax) }
}

struct Input<'a> {
    v: &'a View<'a>,
    pos: u64,
    end: u64,
    buf: [u8; 2048],
}
impl<'a> Input<'a> {
    fn new(v: &'a View<'a>, pos: u64) -> Self {
        Self {
            v,
            pos,
            end: pos,
            buf: [0; 2048],
        }
    }
    fn byte(&mut self) -> Result<u8> {
        if self.pos >= self.end {
            require(self.pos < self.v.len())?;
            let n = (self.v.len() - self.pos).min(self.buf.len() as u64) as usize;
            // Place bytes at the end so the index depends only on the
            // current and final positions, including short tail reads.
            self.v.read_at(self.pos, &mut self.buf[2048 - n..])?;
            self.end = self.pos + n as u64;
        }
        let byte = self.buf[2048 - (self.end - self.pos) as usize];
        self.pos += 1;
        Ok(byte)
    }
    fn number(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes([self.byte()?, self.byte()?]))
    }
    fn marker(&mut self) -> Result<u8> {
        require(self.byte()? == 0xff)?;
        loop {
            let b = self.byte()?;
            if b != 0xff {
                return Ok(b);
            }
        }
    }
}

#[derive(Default)]
struct Table {
    // Exclusive upper bound for canonical codes of each length.
    ends: [u32; 16],
    counts: [usize; 16],
    symbols: Vec<u8>,
}
impl Table {
    fn parse(input: &mut Input<'_>) -> Result<Self> {
        let mut t = Self::default();
        let (mut code, mut count) = (0u32, 0usize);
        for i in 0..16 {
            let n = input.byte()?;
            code = (code << 1) + u32::from(n);
            count += usize::from(n);
            // The all-ones code must stay free for padding.
            require(code < 2 << i && count <= 256)?;
            t.ends[i] = code;
            t.counts[i] = count;
        }
        require(count > 0)?;
        for _ in 0..count {
            t.symbols.push(input.byte()?);
        }
        Ok(t)
    }
    fn decode(&self, input: &mut Input<'_>, bits: &mut Bits) -> Result<u8> {
        let mut code = 0u32;
        for i in 0..16 {
            code = (code << 1) | u32::from(bits.bit(input)?);
            if code < self.ends[i] {
                let distance = (self.ends[i] - code) as usize;
                return Ok(self.symbols[self.counts[i] - distance]);
            }
        }
        Err(Error::Syntax)
    }
}

#[derive(Default, Clone, Copy)]
struct Component {
    id: u8,
    count: u8,
    quant: u8,
    dc: usize,
    ac: usize,
}

#[derive(Default)]
struct Header {
    metadata_end: u64,
    total: u64,
    restart: u64,
    dc: [Table; 4],
    ac: [Table; 4],
    components: [Component; 4],
    num: usize,
}
impl Header {
    fn parse(&mut self, r: &mut Input<'_>) -> Result<()> {
        require(r.number()? == 0xffd8)?;
        let mut quant = [false; 4];
        for _ in 0..4096 {
            let m = r.marker()?;
            let len = u64::from(r.number()?);
            require(len >= 2)?;
            let end = r.pos + (len - 2);
            match m {
                0xe0..=0xef | 0xfe => {
                    self.metadata_end = end;
                    r.pos = end;
                }
                0xdb => {
                    while r.pos < end {
                        let id = usize::from(r.byte()?);
                        if id >= 16 {
                            return Err(Error::Unsupported);
                        }
                        require(id < 4)?;
                        for _ in 0..64 {
                            require(r.byte()? != 0)?;
                        }
                        quant[id] = true;
                    }
                }
                0xc4 => {
                    while r.pos < end {
                        let id = r.byte()?;
                        let table = Table::parse(r)?;
                        match id {
                            0..=3 => self.dc[id as usize] = table,
                            16..=19 => self.ac[(id - 16) as usize] = table,
                            _ => return Err(Error::Syntax),
                        }
                    }
                }
                0xdd => {
                    require(len == 4)?;
                    self.restart = u64::from(r.number()?);
                }
                0xc0 | 0xc1 => {
                    require(self.num == 0)?;
                    if r.byte()? != 8 {
                        return Err(Error::Unsupported);
                    }
                    let h = u64::from(r.number()?);
                    let w = u64::from(r.number()?);
                    self.num = usize::from(r.byte()?);
                    require(w != 0 && h != 0 && (1..=4).contains(&self.num))?;
                    let (mut x, mut y, mut blocks) = (1u64, 1u64, 0u8);
                    for i in 0..self.num {
                        let id = r.byte()?;
                        require(self.components[..i].iter().all(|c| c.id != id))?;
                        let size = r.byte()?;
                        let (a, b) = (size >> 4, size & 15);
                        require((1..=4).contains(&a) && (1..=4).contains(&b))?;
                        let q = r.byte()?;
                        require(q < 4)?;
                        let count = if self.num == 1 {
                            1
                        } else {
                            x = x.max(u64::from(a));
                            y = y.max(u64::from(b));
                            a * b
                        };
                        self.components[i] = Component {
                            id,
                            count,
                            quant: q,
                            ..Component::default()
                        };
                        blocks += count;
                    }
                    require(blocks <= 10)?;
                    self.total = w.div_ceil(8 * x) * h.div_ceil(8 * y);
                }
                0xda => {
                    require(self.num > 0)?;
                    if usize::from(r.byte()?) != self.num {
                        return Err(Error::Unsupported);
                    }
                    let frame = self.components;
                    for i in 0..self.num {
                        let id = r.byte()?;
                        let mut c = *frame[..self.num]
                            .iter()
                            .find(|c| c.id == id)
                            .ok_or(Error::Syntax)?;
                        require(self.components[..i].iter().all(|c| c.id != id))?;
                        let pair = r.byte()?;
                        c.dc = usize::from(pair >> 4);
                        c.ac = usize::from(pair & 15);
                        require(quant[c.quant as usize] && c.dc < 4 && c.ac < 4)?;
                        require(
                            !self.dc[c.dc].symbols.is_empty() && !self.ac[c.ac].symbols.is_empty(),
                        )?;
                        self.components[i] = c;
                    }
                    require(r.byte()? == 0 && r.byte()? == 63 && r.byte()? == 0 && r.pos == end)?;
                    return Ok(());
                }
                0xc2..=0xcf => return Err(Error::Unsupported),
                _ => return Err(Error::Syntax),
            }
            require(r.pos == end)?;
        }
        Err(Error::Syntax)
    }
}

#[derive(Clone, Copy, Default)]
struct Bits {
    byte: u8,
    left: u8,
}
impl Bits {
    fn bit(&mut self, r: &mut Input<'_>) -> Result<u8> {
        if self.left == 0 {
            self.byte = r.byte()?;
            if self.byte == 255 {
                require(r.byte()? == 0)?;
            }
            self.left = 8;
        }
        self.left -= 1;
        Ok((self.byte >> self.left) & 1)
    }
    fn take(&mut self, r: &mut Input<'_>, n: u8) -> Result<i32> {
        let mut value = 0;
        for _ in 0..n {
            value = (value << 1) | i32::from(self.bit(r)?);
        }
        Ok(value)
    }
    fn finish(&mut self) -> Result<()> {
        let mask = (1u8 << self.left) - 1;
        require(self.byte & mask == mask)?;
        self.left = 0;
        Ok(())
    }
}

#[derive(Default, Clone, Copy)]
struct State {
    pos: u64,
    mcu: u64,
    bits: Bits,
    dc: [i32; 4],
}
impl State {
    fn unit(&mut self, h: &Header, r: &mut Input<'_>) -> Result<()> {
        if h.restart > 0 && self.mcu != 0 && self.mcu.is_multiple_of(h.restart) {
            self.bits.finish()?;
            let n = ((self.mcu / h.restart - 1) % 8) as u8;
            require(r.marker()? == 0xd0 + n)?;
            self.dc.fill(0);
        }
        for (idx, c) in h.components[..h.num].iter().enumerate() {
            for _ in 0..c.count {
                let n = h.dc[c.dc].decode(r, &mut self.bits)?;
                require(n <= 11)?;
                let value = self.bits.take(r, n)?;
                let diff = if n > 0 && value < (1 << (n - 1)) {
                    value + 1 - (1 << n)
                } else {
                    value
                };
                self.dc[idx] += diff;
                require((-1024..=1023).contains(&self.dc[idx]))?;
                let mut k = 1u16;
                while k < 64 {
                    let sym = h.ac[c.ac].decode(r, &mut self.bits)?;
                    let n = sym & 15;
                    if sym == 0 {
                        break;
                    }
                    require(sym == 0xf0 || (1..=10).contains(&n))?;
                    k += 1 + u16::from(sym >> 4);
                    require(k <= 64)?;
                    self.bits.take(r, n)?;
                }
            }
        }
        self.mcu += 1;
        Ok(())
    }
}

fn decode(
    s: &Search<'_>,
    h: &Header,
    r: &mut Input<'_>,
    mut state: State,
    mut checkpoints: Option<&mut VecDeque<State>>,
) -> Result<u64> {
    loop {
        if let Some(log) = &mut checkpoints {
            // Keep the last MCU start at or before each block boundary.
            // Restoring one also restores unread bits and predictor values.
            state.pos = r.pos;
            if log
                .back()
                .is_some_and(|a| a.pos.div_ceil(s.block) == r.pos.div_ceil(s.block))
            {
                log.pop_back();
            }
            log.push_back(state);
            if log.len() > LOOKBACK as usize + 2 {
                log.pop_front();
            }
        }
        if state.mcu == h.total {
            break;
        }
        if state.mcu.is_multiple_of(256) {
            s.spend(32 * (h.total - state.mcu).min(256))?;
        }
        state.unit(h, r)?;
    }
    state.bits.finish()?;
    require(r.marker()? == 0xd9)?;
    Ok(r.pos)
}

fn replay(s: &Search<'_>, v: &View<'_>, split: u64, h: &Header, cp: Option<State>) -> Result<u64> {
    if let Some(state) = cp {
        let mut r = Input::new(v, state.pos);
        decode(s, h, &mut r, state, None)
    } else {
        let mut r = Input::new(v, 0);
        let mut parsed = Header::default();
        parsed.parse(&mut r)?;
        require(parsed.metadata_end <= split)?;
        decode(s, &parsed, &mut r, State::default(), None)
    }
}

pub(super) fn valid(s: &Search<'_>) -> io::Result<bool> {
    match replay(s, &s.image, s.image.len(), &Header::default(), None) {
        Ok(end) => Ok(end == s.image.len()),
        Err(Error::Io(e)) => Err(e),
        Err(Error::Syntax | Error::Unsupported) => Ok(false),
    }
}

pub(super) fn search(s: &mut Search<'_>) -> io::Result<()> {
    let mut h = Header::default();
    let mut r = Input::new(&s.image, 0);
    let mut log = VecDeque::new();
    let result = h
        .parse(&mut r)
        .and_then(|()| decode(s, &h, &mut r, State::default(), Some(&mut log)));
    match result {
        Ok(_) | Err(Error::Unsupported) => return Ok(()),
        Err(Error::Io(e)) => return Err(e),
        Err(Error::Syntax) => s.keep_original = log.is_empty(),
    }
    // At physical EOF the next byte can be in an earlier allocation unit.
    let stop = if r.pos == s.image.len() {
        r.pos
    } else {
        r.pos.saturating_sub(1)
    };
    let near = stop.min(s.max - 1) / s.block;
    let first = near.saturating_sub(LOOKBACK - 1).max(1);
    for i in (first..=near).rev() {
        let split = i * s.block;
        if split < h.metadata_end {
            break;
        }
        let cp = log.iter().rev().find(|st| st.pos <= split).copied();
        if split > s.image.len() {
            continue;
        }
        for skip in s.jumps(split) {
            let v = s.mapped(Gap { split, skip })?;
            match replay(s, &v, split, &h, cp) {
                Ok(end) => {
                    s.validate(&v, Some(end))?;
                    if s.ambiguous {
                        return Ok(());
                    }
                }
                Err(Error::Io(e)) => return Err(e),
                Err(_) => (),
            }
        }
    }
    // A fragmented coding table may fail before the first checkpoint.
    // Retain the ordinary contiguous fallback for headers this decoder
    // cannot handle, but still allow a fully validated multi-run repair.
    if s.found.is_none() && s.max > 2 * s.block {
        chain::search(s)?;
    }
    Ok(())
}

/// Continue the bounded search only if the decoder can reach another
/// allocation boundary. Re-run from the header to avoid inheriting any
/// predictor or bit state from a different mapping.
pub(super) fn advance(
    s: &mut Search<'_>,
    v: &View<'_>,
    first_split: Option<u64>,
) -> io::Result<Option<chain::Window>> {
    let mut h = Header::default();
    let mut r = Input::new(v, 0);
    let result = h.parse(&mut r).and_then(|()| {
        require(first_split.is_none_or(|n| h.metadata_end <= n))?;
        decode(s, &h, &mut r, State::default(), None)
    });
    match result {
        Ok(size) => {
            if first_split.is_some() {
                s.validate(v, Some(size))?;
            }
            Ok(None)
        }
        Err(Error::Io(e)) => Err(e),
        Err(Error::Unsupported) => Ok(None),
        Err(Error::Syntax) => {
            if first_split.is_some_and(|n| h.metadata_end > n) {
                return Ok(None);
            }
            let stop = if r.pos == v.len() { r.pos + 1 } else { r.pos };
            let lo = (stop.saturating_sub(1) / s.block).saturating_sub(LOOKBACK - 1) * s.block;
            Ok(Some(chain::Window::without_crc(
                lo.max(h.metadata_end),
                stop,
            )))
        }
    }
}
