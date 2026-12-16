use super::*;
use std::io::{BufReader, Read, Seek, SeekFrom};

pub(super) fn djvu(v: &View<'_>) -> Probe {
    let h = read::<16>(v, 0)?;
    let end = be32(&h[8..]) + 12;
    require!(matches!(&h[12..], b"DJVU" | b"DJVM" | b"DJVI" | b"THUM"));
    let mut p = 16;
    for _ in 0..1_000_000 {
        require!(p + 8 <= end);
        let h = read::<8>(v, p)?;
        require!(h[..4].iter().all(|c| c.is_ascii_graphic() || *c == 32));
        p += 8 + be32(&h[4..]);
        if p == end {
            return found(v, "djv", end);
        }
        p += p & 1;
        if p == end {
            return found(v, "djv", end);
        }
    }
    Ok(None)
}

pub(super) fn icns(v: &View<'_>) -> Probe {
    let end = be32(&read::<4>(v, 4)?);
    let mut p = 8;
    let mut icon = false;
    for _ in 0..4096 {
        require!(p + 8 <= end);
        let h = read::<8>(v, p)?;
        let len = be32(&h[4..]);
        require!(len >= 8 && p + len <= end);
        icon |= len > 8
            && matches!(
                &h[..4],
                b"ICON"
                    | b"ICN#"
                    | b"icm#"
                    | b"icm4"
                    | b"icm8"
                    | b"ics#"
                    | b"ics4"
                    | b"ics8"
                    | b"is32"
                    | b"icl4"
                    | b"icl8"
                    | b"il32"
                    | b"ich#"
                    | b"ich4"
                    | b"ich8"
                    | b"ih32"
                    | b"it32"
                    | b"icp4"
                    | b"icp5"
                    | b"icp6"
                    | b"ic07"
                    | b"ic08"
                    | b"ic09"
                    | b"ic10"
                    | b"ic11"
                    | b"ic12"
                    | b"ic13"
                    | b"ic14"
                    | b"ic04"
                    | b"ic05"
                    | b"ic06"
            );
        p += len;
        if p == end {
            require!(icon);
            return found(v, "icns", end);
        }
    }
    Ok(None)
}

pub(super) fn jp2(v: &View<'_>) -> Probe {
    let mut p = 12;
    let mut header = false;
    let mut code = false;
    for _ in 0..65536 {
        if code && v.len() - p < 8 {
            return found(v, "jp2", p);
        }
        let b = read::<8>(v, p)?;
        let kind = &b[4..];
        if code && !matches!(kind, b"xml " | b"uuid" | b"uinf" | b"jp2i" | b"free") {
            return found(v, "jp2", p);
        }
        let (size, data) = if be32(&b) == 1 {
            (be64(&read::<8>(v, p + 8)?), p + 16)
        } else {
            (be32(&b), p + 8)
        };
        require!(size >= data - p && size <= 1 << 48 && (p != 12 || kind == b"ftyp"));
        let len = size - (data - p);
        match kind {
            b"ftyp" => require!(p == 12 && len >= 12 && read::<4>(v, data)? == *b"jp2 "),
            b"jp2h" => {
                require!(!header && len >= 22);
                let ih = read::<22>(v, data)?;
                require!(
                    be32(&ih) == 22
                        && &ih[4..8] == b"ihdr"
                        && be32(&ih[8..]) > 0
                        && be32(&ih[12..]) > 0
                        && be16(&ih[16..]) > 0
                        && ih[19] == 7
                );
                header = true;
            }
            b"jp2c" => {
                require!(
                    header
                        && len >= 6
                        && read::<4>(v, data)? == [255, 79, 255, 81]
                        && read::<2>(v, p + size - 2)? == [255, 217]
                );
                code = true;
            }
            _ => {}
        }
        p += size;
        if p > v.len() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
    Ok(None)
}

pub(super) fn dpx(v: &View<'_>) -> Probe {
    let h = read::<820>(v, 0)?;
    let get = if h[0] == b'S' { be32 } else { le32 };
    let offset = get(&h[4..]);
    let len = get(&h[16..]);
    require!(
        matches!(&h[8..12], b"V1.0" | b"V2.0")
            && offset >= 1664
            && len > offset
            && len < 0xffffffff
    );
    let (width, height) = (get(&h[772..]), get(&h[776..]));
    require!((1..=1_000_000).contains(&width) && (1..=1_000_000).contains(&height));
    let short = if h[0] == b'S' { be16 } else { le16 };
    require!((1..=8).contains(&short(&h[770..])));
    // Some writers store a byte count for 8-bit RGB even when the
    // single uncompressed element contains 16-bit samples.
    if short(&h[770..]) == 1
        && h[800] == 50
        && h[803] == 16
        && get(&h[804..]) == 0
        && get(&h[808..]) == offset
        && h[812..820] == [0; 8]
        && len == offset + width * height * 3
        && width.is_multiple_of(2)
    {
        return found(v, "dpx", offset + width * height * 6);
    }
    found(v, "dpx", len)
}

pub(super) fn raf(v: &View<'_>) -> Probe {
    let h = read::<108>(v, 0)?;
    let mut end = 108;
    for pair in h[84..].as_chunks::<8>().0 {
        let off = be32(pair);
        let len = be32(&pair[4..]);
        require!(off >= end && len > 0);
        end = off + len;
    }
    require!(read::<3>(v, be32(&h[84..]))? == [255, 216, 255]);
    found(v, "raf", end)
}

pub(super) fn photoshop(v: &View<'_>) -> Probe {
    let h = read::<26>(v, 0)?;
    let channels = be16(&h[12..]);
    let height = be32(&h[14..]);
    let width = be32(&h[18..]);
    let depth = be16(&h[22..]);
    require!(
        h[6..12] == [0; 6]
            && (1..=56).contains(&channels)
            && (1..=300000).contains(&height)
            && (1..=300000).contains(&width)
    );
    require!(matches!(depth, 1 | 8 | 16 | 32) && matches!(be16(&h[24..]),0..=4|7..=9));
    let mut p = 26;
    for _ in 0..2 {
        p += 4 + be32(&read::<4>(v, p)?);
    }
    let n = be64(&read::<8>(v, p)?);
    require!(n <= 1 << 48);
    p += 8 + n;
    let compression = be16(&read::<2>(v, p)?);
    p += 2;
    let rows = height * channels;
    let row = (width * depth).div_ceil(8);
    match compression {
        0 => p += rows * row,
        1 => {
            let mut reader = BufReader::new(v.clone());
            reader.seek(SeekFrom::Start(p))?;
            let mut b = [0; 4];
            for _ in 0..rows {
                reader.read_exact(&mut b)?;
                let len = be32(&b);
                require!((1..=2 * row + 2).contains(&len));
                p += 4 + len;
            }
        }
        _ => return Ok(None),
    }
    found(v, "psb", p)
}

pub(super) fn pcx(v: &View<'_>) -> Probe {
    let h = read::<128>(v, 0)?;
    let depth = u64::from(h[3]);
    let planes = u64::from(h[65]);
    let stride = le16(&h[66..]);
    let x = le16(&h[4..]);
    let y = le16(&h[6..]);
    require!(matches!(depth, 1 | 2 | 4 | 8) && (1..=4).contains(&planes) && h[64] == 0);
    require!(le16(&h[8..]) >= x && le16(&h[10..]) >= y);
    let width = le16(&h[8..]) - x + 1;
    let height = le16(&h[10..]) - y + 1;
    require!(
        stride >= (width * depth).div_ceil(8)
            && stride.is_multiple_of(2)
            && stride * height * planes <= 1 << 30
    );
    let mut r = BufReader::new(v.clone());
    r.seek(SeekFrom::Start(128))?;
    let mut p = 128;
    let mut b = [0];
    for _ in 0..height {
        let mut remaining = stride * planes;
        while remaining > 0 {
            r.read_exact(&mut b)?;
            p += 1;
            let count = if b[0] >= 192 {
                let len = u64::from(b[0] & 63);
                require!(len > 0 && len <= remaining);
                r.read_exact(&mut b)?;
                p += 1;
                len
            } else {
                1
            };
            remaining -= count;
        }
    }
    if planes == 1 && depth == 8 && p < v.len() && read::<1>(v, p)?[0] == 12 {
        p += 769;
    }
    found(v, "pcx", p)
}

pub(super) fn netpbm(v: &View<'_>) -> Probe {
    let kind = read::<1>(v, 1)?[0];
    let n = if kind == b'4' { 2 } else { 3 };
    // Stop exactly after the final separator. The first binary pixel may
    // itself be whitespace or '#'.
    let mut fields = [0u64, 0, 1];
    let mut p = 2;
    for value in &mut fields[..n] {
        let mut number = None;
        let mut comment = false;
        loop {
            require!(p < 4096);
            let b = read::<1>(v, p)?[0];
            p += 1;
            if comment {
                comment = b != b'\n';
                continue;
            }
            if b.is_ascii_digit() {
                let x = number.unwrap_or(0) * 10 + u64::from(b - b'0');
                require!(x <= 1_000_000);
                number = Some(x);
            } else if b.is_ascii_whitespace() {
                if let Some(x) = number {
                    require!(x > 0);
                    *value = x;
                    break;
                }
            } else if b == b'#' && number.is_none() {
                comment = true;
            } else {
                return Ok(None);
            }
        }
    }
    let [w, h, max] = fields;
    require!(max <= 65535);
    let width = if max < 256 { 1 } else { 2 };
    let (ext, stride) = match kind {
        b'4' => ("pbm", w.div_ceil(8)),
        b'5' => ("pgm", w * width),
        _ => ("ppm", w * width * 3),
    };
    found(v, ext, p + h * stride)
}

fn exr_name(v: &View<'_>, p: &mut u64) -> io::Result<Option<Vec<u8>>> {
    let mut name = Vec::new();
    for _ in 0..256 {
        let c = read::<1>(v, *p)?[0];
        *p += 1;
        if c == 0 {
            return Ok(Some(name));
        }
        name.push(c);
    }
    Ok(None)
}

// Single-part, non-deep EXR. The offset table is in logical order even
// when the chunks themselves are emitted in a different physical order.
pub(super) fn exr(v: &View<'_>) -> Probe {
    let version = le32(&read::<4>(v, 4)?);
    require!(matches!(version, 1 | 2 | 0x402 | 0x202 | 0x602));
    let mut p = 8;
    let mut window = None;
    let mut lines = None;
    let mut channels = false;
    let mut tiles = None;
    for _ in 0..4096 {
        let Some(key) = exr_name(v, &mut p)? else {
            return Ok(None);
        };
        if key.is_empty() {
            let (Some((y, width, height)), Some(lines)) = (window, lines) else {
                return Ok(None);
            };
            require!(channels && tiles.is_some() == (version & 0x200 != 0));
            if let Some(tiles) = tiles {
                return exr_tiles(v, p, width, height, tiles);
            }
            return exr_chunks(v, p, height.div_ceil(lines), |off, i| {
                let h = read::<8>(v, off)?;
                require!(le_i32(&h) == y + (i * lines) as i64);
                Ok(Some((8, le32(&h[4..]))))
            });
        }
        let Some(kind) = exr_name(v, &mut p)? else {
            return Ok(None);
        };
        let n = le32(&read::<4>(v, p)?);
        p += 4;
        require!(n <= 1 << 28);
        match key.as_slice() {
            b"dataWindow" => {
                require!(kind == b"box2i" && n == 16 && window.is_none());
                let b = read::<16>(v, p)?;
                let int = |i| le_i32(&b[i..]);
                require!(int(0) <= int(8) && int(4) <= int(12));
                window = Some((
                    int(4),
                    (int(8) - int(0) + 1) as u64,
                    (int(12) - int(4) + 1) as u64,
                ));
            }
            b"tiles" => {
                require!(kind == b"tiledesc" && n == 9 && tiles.is_none());
                tiles = Some(read::<9>(v, p)?);
            }
            b"compression" => {
                require!(kind == b"compression" && n == 1 && lines.is_none());
                lines = Some(match read::<1>(v, p)?[0] {
                    0..=2 => 1,
                    3 | 5 => 16,
                    4 | 6..=8 => 32,
                    9 => 256,
                    _ => return Ok(None),
                });
            }
            b"channels" => {
                require!(
                    kind == b"chlist" && n >= 19 && !channels && read::<1>(v, p + n - 1)?[0] == 0
                );
                channels = true;
            }
            _ => {}
        }
        p += n;
    }
    Ok(None)
}

fn le_i32(b: &[u8]) -> i64 {
    i32::from_le_bytes(b[..4].try_into().unwrap()).into()
}

fn exr_tiles(v: &View<'_>, p: u64, width: u64, height: u64, desc: [u8; 9]) -> Probe {
    let (w, h) = (le32(&desc), le32(&desc[4..]));
    let mode = desc[8] & 15;
    let up = desc[8] >> 4;
    require!(w > 0 && h > 0 && mode <= 2 && up <= 1);

    // The rounding rule applies both to level dimensions and to the
    // number of levels. Mipmaps halve both axes. Ripmaps vary them
    // independently, with x levels changing fastest.
    let levels = |n: u64| {
        if up == 0 {
            n.ilog2() + 1
        } else {
            n.next_power_of_two().ilog2() + 1
        }
    };
    let tiles = |n: u64, l: u32, side| {
        let dim = if up == 0 { n >> l } else { n.div_ceil(1 << l) };
        dim.max(1).div_ceil(side)
    };
    let nx = match mode {
        1 => levels(width.max(height)),
        2 => levels(width),
        _ => 1,
    };
    let ny = if mode == 2 { levels(height) } else { 1 };
    let mut layout = Vec::new();
    let mut count = 0;
    for row in 0..ny {
        for x in 0..nx {
            let y = if mode == 1 { x } else { row };
            let cols = tiles(width, x, w);
            let rows = tiles(height, y, h);
            require!(cols <= (1_048_576 - count) / rows);
            layout.push((count, cols, x, y));
            count += cols * rows;
        }
    }
    exr_chunks(v, p, count, |off, i| {
        let index = layout.partition_point(|level| level.0 <= i) - 1;
        let (base, cols, x, y) = layout[index];
        let h = read::<20>(v, off)?;
        require!(le32(&h) == (i - base) % cols && le32(&h[4..]) == (i - base) / cols);
        require!(le32(&h[8..]) == u64::from(x) && le32(&h[12..]) == u64::from(y));
        Ok(Some((20, le32(&h[16..]))))
    })
}

fn exr_chunks(
    v: &View<'_>,
    p: u64,
    count: u64,
    header: impl Fn(u64, u64) -> io::Result<Option<(u64, u64)>>,
) -> Probe {
    require!(count <= 1_048_576);
    let mut start = p + 8 * count;
    let mut offsets = Vec::new();
    for i in 0..count {
        let off = le64(&read::<8>(v, p + 8 * i)?);
        require!((start..=i64::MAX as u64).contains(&off));
        offsets.push((off, i));
    }
    offsets.sort_unstable();
    for (off, i) in offsets {
        require!(off == start);
        let Some((prefix, len)) = header(off, i)? else {
            return Ok(None);
        };
        require!((1..=i32::MAX as u64).contains(&len));
        start += prefix + len;
    }
    found(v, "exr", start)
}
