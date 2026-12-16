//! QuickDraw PICT v2. The 16-bit picture size is unreliable, so consume
//! complete word-aligned opcodes until EndPic at a record boundary.
use super::*;

pub(super) fn file(v: &View<'_>) -> End {
    let h = read::<40>(v, 512)?;
    require!(
        be16(&h[6..]) > be16(&h[2..])
            && be16(&h[8..]) > be16(&h[4..])
            && h[10..16] == [0, 17, 2, 255, 12, 0]
            && matches!(be16(&h[16..]), 0xfffe | 0xffff)
    );
    let mut p = 552;
    let mut drawn = false;
    let mut rows_left = 1_000_000;
    for _ in 0..1_000_000 {
        require!(p < 1 << 30);
        let op = be16(&read::<2>(v, p)?);
        p += 2;
        let n = match op {
            0xff => return Ok(drawn.then_some(p)),
            0 | 0x1c | 0x1e => 0,
            3..=5 | 8 | 13 | 21 | 22 | 0xa0 => 2,
            6 | 7 | 11 | 12 | 14 | 15 => 4,
            0x1a | 0x1b | 0x1d | 0x1f => 6,
            2 | 9 | 10 | 16 => 8,
            0x20..=0x23 => {
                drawn = true;
                [8, 4, 6, 2][(op - 0x20) as usize]
            }
            0x28..=0x2b => {
                drawn = true;
                let pos = [4, 1, 1, 2][(op - 0x28) as usize];
                pos + 1 + u64::from(read::<1>(v, p + pos)?[0])
            }
            0x30..=0x34 | 0x40..=0x44 | 0x50..=0x54 | 0x60..=0x64 => {
                drawn = true;
                if op >= 0x60 { 12 } else { 8 }
            }
            0x38..=0x3c | 0x48..=0x4c | 0x58..=0x5c | 0x78..=0x7c | 0x88..=0x8c => 0,
            0x68..=0x6c => 4,
            1 | 0x70..=0x74 | 0x80..=0x84 => {
                let len = be16(&read::<2>(v, p)?);
                require!(len >= 10 && len.is_multiple_of(2));
                drawn |= op != 1;
                len
            }
            0x90 | 0x91 | 0x98..=0x9b => {
                let Some(end) = raster(v, p, op, &mut rows_left)? else {
                    return Ok(None);
                };
                drawn = true;
                end - p
            }
            0xa1 => 4 + be16(&read::<2>(v, p + 2)?),
            0x8200 | 0x8201 => {
                let len = be32(&read::<4>(v, p)?);
                require!(len >= 68);
                drawn = true;
                4 + len
            }
            _ => return Ok(None),
        };
        p += n.next_multiple_of(2);
    }
    Ok(None)
}

fn raster(v: &View<'_>, mut p: u64, op: u64, rows_left: &mut u64) -> End {
    let direct = op >= 0x9a;
    if direct {
        p += 4; // PixMap base address
    }
    let h = read::<10>(v, p)?;
    let stride = be16(&h) & 0x3fff;
    let pixmap = h[0] & 128 != 0;
    let top = be16(&h[2..]);
    let bottom = be16(&h[6..]);
    require!(
        bottom > top
            && bottom - top <= *rows_left
            && stride > 0
            && be16(&h[8..]) > be16(&h[4..])
            && (!direct || pixmap)
    );
    let width = be16(&h[8..]) - be16(&h[4..]);
    require!(width <= stride * 8);
    *rows_left -= bottom - top;
    p += 10;
    let mut output = stride;
    let mut packed = op >= 0x98 && stride >= 8;
    if pixmap {
        let pm = read::<36>(v, p)?;
        p += 36;
        let pack = be16(&pm[2..]);
        let depth = be16(&pm[18..]);
        let channels = be16(&pm[20..]);
        require!(width * depth <= stride * 8);
        if direct {
            require!(
                depth == 32
                    && matches!(channels, 3 | 4)
                    && stride.is_multiple_of(4)
                    && matches!(pack, 1 | 4)
            );
            packed = pack == 4 && stride >= 8;
            output = stride / 4 * channels;
        } else {
            require!(matches!(depth, 1 | 2 | 4 | 8) && channels == 1 && pack == 0);
            let palette = 1 + be16(&read::<2>(v, p + 6)?);
            require!(palette <= 256);
            p += 8 + 8 * palette;
        }
    }
    p += 18; // srcRect, dstRect and mode
    if op & 1 != 0 {
        let n = be16(&read::<2>(v, p)?);
        require!(n >= 10 && n.is_multiple_of(2));
        p += n;
    }
    if !packed {
        return Ok(Some(p + stride * (bottom - top)));
    }
    let mut row = Vec::new();
    for _ in top..bottom {
        let n = if stride > 250 {
            p += 2;
            be16(&read::<2>(v, p - 2)?)
        } else {
            p += 1;
            u64::from(read::<1>(v, p - 1)?[0])
        };
        require!(n > 0 && n <= 2 * output && p + n <= 1 << 30);
        row.resize(n as usize, 0);
        v.read_at(p, &mut row)?;
        require!(packbits(&row, output));
        p += n;
    }
    Ok(Some(p))
}

fn packbits(mut row: &[u8], mut left: u64) -> bool {
    while let Some((&op, data)) = row.split_first() {
        let (input, output) = match op {
            0..=127 => (usize::from(op) + 1, u64::from(op) + 1),
            128 => (0, 0),
            _ => (1, 257 - u64::from(op)),
        };
        if input > data.len() || output > left {
            return false;
        }
        row = &data[input..];
        left -= output;
    }
    left == 0
}
