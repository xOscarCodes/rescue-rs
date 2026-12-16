//! Packed game resources and music scores.
use crate::View;
use std::io::{self, BufReader, Read};

#[cfg(test)]
mod tests;

macro_rules! require {
    ($condition:expr) => {
        if !$condition {
            return Ok(None);
        }
    };
}

pub(super) fn boundary(key: &str, v: &View<'_>) -> io::Result<Option<u64>> {
    match key {
        "maxis" => dbpf(v),
        "gpx" => bcfz(v),
        _ => Ok(None),
    }
}

fn word(b: &[u8], offset: usize) -> u64 {
    u32::from_le_bytes(b[offset..offset + 4].try_into().unwrap()).into()
}

// See https://modthesims.info/wiki.php?title=DBPF and title=Sims_3:DBPF.
// All positions, lengths and counts are 32-bit. Use u64 for sums and products.
fn dbpf(v: &View<'_>) -> io::Result<Option<u64>> {
    let mut header = [0; 96];
    v.read_at(0, &mut header)?;
    let h = |at| word(&header, at);
    require!(&header[..4] == b"DBPF");
    let (count, index_size) = (h(36), h(44));
    let (holes, hole_start, hole_size) = (h(48), h(52), h(56));
    require!(count > 0 && count + holes <= 262144);
    require!(hole_size == 8 * holes && (holes == 0) == (hole_start == 0));
    let hole_end = hole_start + hole_size;
    require!(hole_end <= v.len() && (holes == 0 || hole_start >= 96));

    // Derive the width independently of the declared table length.
    let modern = h(4) == 2;
    let (index, prefix, width) = match (h(4), h(8), h(32), h(60)) {
        (1, 0, 7, 0) | (1, 0..=1, 7, 1) => (h(40), 0, 20),
        (1, 0..=1, 7, 2) => (h(40), 0, 24),
        (2, 0, 0, 3) => {
            // Only type, group and high instance ID can be shared here.
            let index = h(64);
            require!(holes == 0 && h(68) == 0 && (h(40) == 0 || h(40) == index));
            require!(index >= 96 && index_size >= 4 && index + index_size <= v.len());
            let mut flags = [0; 4];
            v.read_at(index, &mut flags)?;
            let mask = u32::from_le_bytes(flags);
            require!(mask <= 7);
            let shared = 4 * u64::from(mask.count_ones());
            (index, 4 + shared, 32 - shared)
        }
        _ => return Ok(None),
    };
    let index_end = index + index_size;
    require!(index >= 96 && index_size == prefix + count * width && index_end <= v.len());
    let mut ranges = Vec::with_capacity((count + holes + 2) as usize);
    ranges.push((index, index_end));
    if holes != 0 {
        ranges.push((hole_start, hole_end));
        let mut input = BufReader::new(v.suffix(hole_start)?.take(hole_size));
        for _ in 0..holes {
            let mut row = [0; 8];
            input.read_exact(&mut row)?;
            let start = word(&row, 0);
            ranges.push((start, start + word(&row, 4)));
        }
    }
    let mut input = BufReader::new(v.suffix(index + prefix)?.take(index_size - prefix));
    let mut row = [0; 32];
    let offset = width as usize - if modern { 16 } else { 8 };
    for _ in 0..count {
        input.read_exact(&mut row[..width as usize])?;
        let start = word(&row, offset);
        let mut size = word(&row, offset + 4);
        if modern {
            size &= 0x7fff_ffff;
            let expanded = word(&row, offset + 8);
            match word(&row, offset + 12) & 0xffff {
                0 => require!(expanded == size),
                0xffff | 0xfffe | 0x5a42 => require!(expanded != 0),
                _ => return Ok(None),
            }
        }
        ranges.push((start, start + size));
    }
    // Updated packages may store resources after the index. Only measure
    // layouts in which every byte belongs to exactly one declared range.
    ranges.sort_unstable();
    let mut cursor = 96;
    for (start, end) in ranges {
        require!(start == cursor && end > start && end <= v.len());
        cursor = end;
    }
    Ok(Some(cursor))
}

// BCFZ consumes bits most significant first, but stores the distance and
// length low bit first. Count source bytes independently of read-ahead.
#[derive(Default)]
struct Bits {
    byte: u8,
    left: u8,
    used: u64,
}

impl Bits {
    fn read(&mut self, src: &mut impl Read, n: usize) -> io::Result<usize> {
        let mut value = 0;
        for _ in 0..n {
            if self.left == 0 {
                src.read_exact(std::slice::from_mut(&mut self.byte))?;
                self.used += 1;
                self.left = 8;
            }
            self.left -= 1;
            value = value * 2 + usize::from(self.byte >> 7);
            self.byte <<= 1;
        }
        Ok(value)
    }

    fn reversed(&mut self, src: &mut impl Read, n: usize) -> io::Result<usize> {
        Ok(self.read(src, n)?.reverse_bits() >> (usize::BITS as usize - n))
    }
}

fn bcfz(v: &View<'_>) -> io::Result<Option<u64>> {
    let mut header = [0; 8];
    v.read_at(0, &mut header)?;
    let expected = word(&header, 4) as usize;
    require!(
        &header[..4] == b"BCFZ" && (12292..=8 << 20).contains(&expected) && expected % 4096 == 4
    );
    let mut input = BufReader::new(v.suffix(8)?);
    let mut bits = Bits::default();
    let mut data = Vec::new();
    while data.len() < expected {
        if bits.read(&mut input, 1)? == 0 {
            let n = bits.reversed(&mut input, 2)?;
            require!(n > 0);
            for _ in 0..n {
                data.push(bits.read(&mut input, 8)? as u8);
            }
            // GP6 can finish a three-byte literal with an extra padding zero.
            if data.len() > expected {
                require!(n == 3 && data.len() == expected + 1 && data[expected - 2..] == [0; 3]);
            }
        } else {
            let width = bits.read(&mut input, 4)?;
            require!(width > 0);
            let distance = bits.reversed(&mut input, width)?;
            let length = bits.reversed(&mut input, width)?;
            require!(length > 0 && length <= distance && distance <= data.len());
            require!(length <= expected - data.len());
            let start = data.len() - distance;
            data.extend_from_within(start..start + length);
        }
        if data.len() >= 4 {
            require!(&data[..4] == b"BCFS");
        }
    }
    require!(bits.byte == 0 && score_entry(&data[4..expected]));
    Ok(Some(8 + bits.used))
}

// Check the BCFS directory's score file and its terminated sector list.
fn score_entry(fs: &[u8]) -> bool {
    let sectors = fs.len() / 4096;
    for (i, row) in fs.as_chunks::<4096>().0.iter().enumerate().skip(1) {
        if word(row, 0) != 2 || &row[4..15] != b"score.gpif\0" {
            continue;
        }
        let count = (word(row, 140) as usize).div_ceil(4096);
        if !(1..=986).contains(&count) || word(row, 148 + count * 4) != 0 {
            return false;
        }
        let mut prev = i;
        for j in 0..count {
            let sector = word(row, 148 + j * 4) as usize;
            if sector <= prev || sector >= sectors {
                return false;
            }
            prev = sector;
        }
        return true;
    }
    false
}
