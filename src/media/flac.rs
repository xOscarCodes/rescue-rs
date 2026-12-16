//! FLAC frame boundaries per RFC 9639. Walk residual codes without decoding
//! samples. Searching for a sync word alone can split the last frame.
use super::*;
use std::io::{BufReader, Read, Seek, SeekFrom};

const CRC16: [u16; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut x = (i as u16) << 8;
        let mut j = 0;
        while j < 8 {
            x = if x & 0x8000 != 0 {
                (x << 1) ^ 0x8005
            } else {
                x << 1
            };
            j += 1;
        }
        table[i] = x;
        i += 1;
    }
    table
};

struct Bits<'a> {
    reader: BufReader<View<'a>>,
    pos: u64,
    end: u64,
    crc: u16,
    byte: u8,
    left: u8,
}

fn malformed() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

impl Bits<'_> {
    fn next(&mut self) -> io::Result<u8> {
        if self.pos == self.end {
            return Err(malformed());
        }
        let mut b = [0];
        self.reader.read_exact(&mut b)?;
        self.pos += 1;
        self.crc = (self.crc << 8) ^ CRC16[(self.crc >> 8) as usize ^ b[0] as usize];
        Ok(b[0])
    }
    fn take(&mut self, mut n: u8) -> io::Result<u64> {
        let mut ret = 0;
        while n > 0 {
            if self.left == 0 {
                self.byte = self.next()?;
                self.left = 8;
            }
            let len = n.min(self.left);
            self.left -= len;
            ret = (ret << len) | (u64::from(self.byte >> self.left) & ((1 << len) - 1));
            n -= len;
        }
        Ok(ret)
    }
    fn skip(&mut self, mut n: u64) -> io::Result<()> {
        let head = n.min(u64::from(self.left));
        self.take(head as u8)?;
        n -= head;
        while n >= 8 {
            self.next()?;
            n -= 8;
        }
        self.take(n as u8)?;
        Ok(())
    }
    fn unary(&mut self) -> io::Result<u64> {
        let mut zeros = 0;
        loop {
            if self.left == 0 {
                self.byte = self.next()?;
                self.left = 8;
            }
            let count = (self.byte << (8 - self.left))
                .leading_zeros()
                .min(u32::from(self.left)) as u8;
            zeros += u64::from(count);
            self.left -= count;
            if self.left != 0 {
                self.left -= 1;
                return Ok(zeros);
            }
        }
    }

    fn subframe(&mut self, samples: u64, bits: u64) -> io::Result<Option<()>> {
        require!(self.take(1)? == 0);
        let mode = self.take(6)?;
        let wasted = if self.take(1)? == 1 {
            self.unary()? + 1
        } else {
            0
        };
        require!(wasted < bits);
        let width = bits - wasted;
        let order = match mode {
            0 | 1 => {
                self.skip(if mode == 0 { width } else { samples * width })?;
                return Ok(Some(()));
            }
            8..=12 => mode - 8,
            32..=63 => mode - 31,
            _ => return Ok(None),
        };
        require!(order <= samples);
        self.skip(order * width)?;
        if mode >= 32 {
            let precision = self.take(4)? + 1;
            require!(precision < 16 && self.take(5)? < 16);
            self.skip(order * precision)?;
        }
        let param = match self.take(2)? {
            0 => 4,
            1 => 5,
            _ => return Ok(None),
        };
        let parts = 1 << self.take(4)?;
        require!(samples.is_multiple_of(parts) && samples / parts >= order);
        for i in 0..parts {
            let count = samples / parts - if i == 0 { order } else { 0 };
            let rice = self.take(param)?;
            if rice == (1 << param) - 1 {
                let width = self.take(5)?;
                self.skip(count * width)?;
            } else {
                for _ in 0..count {
                    self.unary()?;
                    self.skip(rice)?;
                }
            }
        }
        Ok(Some(()))
    }

    fn frame(&mut self, info: &Stream, index: u64, done: u64) -> io::Result<Option<u64>> {
        self.end = self.pos.saturating_add(info.max_bytes);
        self.crc = 0;
        let start = self.pos;
        let h = self.take(32)?;
        require!(h >> 17 == 0x7ffc && h & 1 == 0);
        let code = h >> 12 & 15;
        let rate = h >> 8 & 15;
        let layout = h >> 4 & 15;
        let channels = match layout {
            0..=7 => layout + 1,
            8..=10 => 2,
            _ => return Ok(None),
        };
        let depth = [info.bits, 8, 12, 0, 16, 20, 24, 32][(h >> 1 & 7) as usize];
        require!(depth == info.bits && info.channels == channels);
        let first = self.next()?;
        let bytes = first.leading_ones();
        require!(bytes != 1 && bytes < 8);
        let mut number = u64::from(first & (127 >> bytes));
        for _ in 1..bytes {
            let b = self.next()?;
            require!(b & 192 == 128);
            number = (number << 6) | u64::from(b & 63);
        }
        require!(number == if h & 65536 != 0 { done } else { index });
        let samples = match code {
            0 => return Ok(None),
            1 => 192,
            2..=5 => 576 << (code - 2),
            6 => self.take(8)? + 1,
            7 => self.take(16)? + 1,
            _ => 256 << (code - 8),
        };
        require!(samples <= info.max_samples && (info.total == 0 || done + samples <= info.total));
        let hz = match rate {
            12 => self.take(8)? * 1000,
            13 => self.take(16)?,
            14 => self.take(16)? * 10,
            15 => return Ok(None),
            _ => [
                info.hz, 88200, 176400, 192000, 8000, 16000, 22050, 24000, 32000, 44100, 48000,
                96000,
            ][rate as usize],
        };
        require!(hz == info.hz);
        let mut header = [0; 16];
        let len = (self.pos - start) as usize;
        self.reader.get_ref().read_at(start, &mut header[..len])?;
        let mut check = 0u8;
        for b in &header[..len] {
            check ^= b;
            for _ in 0..8 {
                check = if check & 128 != 0 {
                    (check << 1) ^ 7
                } else {
                    check << 1
                };
            }
        }
        require!(self.next()? == check);
        for channel in 0..channels {
            let side = matches!((layout, channel), (8 | 10, 1) | (9, 0));
            require!(self.subframe(samples, depth + u64::from(side))?.is_some());
        }
        require!(self.take(self.left)? == 0);
        self.take(16)?;
        require!(self.crc == 0);
        Ok(Some(samples))
    }
}

struct Stream {
    hz: u64,
    bits: u64,
    channels: u64,
    total: u64,
    max_bytes: u64,
    max_samples: u64,
}

pub(super) fn flac(v: &View<'_>) -> Probe {
    let h = read::<38>(v, 4)?;
    require!(h[0] & 127 == 0 && be24(&h[1..]) == 34);
    let field = be64(&h[14..]);
    let info = Stream {
        hz: field >> 44,
        bits: 1 + (field >> 36 & 31),
        channels: 1 + (field >> 41 & 7),
        total: field & 0xfffffffff,
        max_bytes: match be24(&h[11..]) {
            0 => 1 << 24,
            n => n,
        },
        max_samples: be16(&h[6..]),
    };
    require!(
        be16(&h[4..]) >= 16 && info.max_samples >= be16(&h[4..]) && info.hz > 0 && info.bits >= 4
    );
    let mut p = 42;
    let mut last = h[0] >= 128;
    for _ in 0..65536 {
        if last {
            break;
        }
        let m = read::<4>(v, p)?;
        require!((1..=6).contains(&(m[0] & 127)));
        p += 4 + be24(&m[1..]);
        last = m[0] >= 128;
    }
    require!(last);
    let mut reader = BufReader::new(v.clone());
    reader.seek(SeekFrom::Start(p))?;
    let mut r = Bits {
        reader,
        pos: p,
        end: 0,
        crc: 0,
        byte: 0,
        left: 0,
    };
    let mut done = 0;
    for index in 0..4_000_000 {
        match r.frame(&info, index, done) {
            Ok(Some(n)) => done += n,
            Ok(None) => return Ok(None),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => return Ok(None),
            Err(e) => return Err(e),
        }
        // RFC 9639 permits an unknown sample count for non-seekable
        // encoders. A following frame sync commits us to checking that
        // frame, including both CRCs. Never skip a damaged final frame.
        if info.total == 0 {
            let remaining = v.len() - r.pos;
            if remaining == 0
                || read::<1>(v, r.pos)?[0] != 0xff
                || read::<1>(v, r.pos + 1)?[0] & 0xfe != 0xf8
            {
                return found(v, "flac", r.pos);
            }
        } else if done == info.total {
            return found(v, "flac", r.pos);
        }
    }
    Ok(None)
}
