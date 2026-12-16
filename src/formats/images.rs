use super::*;

// Skip opaque segments by their declared lengths, including embedded Exif
// thumbnails. In entropy data FF00 encodes FF and restart markers are local.
pub(super) fn jpeg(v: &View<'_>) -> Probe {
    let mut input = v.clone();
    input.seek(SeekFrom::Start(2))?;
    let mut r = BufReader::new(input);
    let (mut frame, mut scans, mut entropy) = (false, false, false);
    let mut scan_data = false;
    let mut markers = 0;
    loop {
        if entropy {
            let buf = r.fill_buf()?;
            if buf.is_empty() {
                return truncated();
            }
            if let Some(n) = memchr::memchr(0xff, buf) {
                scan_data |= n != 0;
                r.consume(n + 1);
            } else {
                scan_data = true;
                let n = buf.len();
                r.consume(n);
                continue;
            }
        } else {
            require!(take::<1>(&mut r)?[0] == 0xff);
        }
        let mut marker = take::<1>(&mut r)?[0];
        while marker == 0xff {
            marker = take::<1>(&mut r)?[0]
        }
        if entropy {
            match marker {
                0 => {
                    scan_data = true;
                    continue;
                }
                0xd0..=0xd7 => continue,
                _ => require!(scan_data),
            }
        }
        markers += 1;
        require!(markers <= MAX_RECORDS);
        if marker == 0xd9 {
            require!(scans);
            return complete(v, r.stream_position()?, "jpg", Integrity::Structural);
        }
        if marker == 1 {
            continue;
        }
        require!(marker >= 0xc0 && !(0xd0..=0xd8).contains(&marker));
        entropy = false;
        let len = be16(&take::<2>(&mut r)?);
        require!(len >= 2);
        let mut skip = len - 2;
        match marker {
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                require!(len >= 11);
                let h = take::<6>(&mut r)?;
                require!(
                    h[0] > 0
                        && be16(&h[1..]) > 0
                        && be16(&h[3..]) > 0
                        && h[5] > 0
                        && len == 8 + 3 * u16::from(h[5])
                );
                skip -= 6;
                frame = true;
            }
            0xda => {
                require!(frame && len >= 8);
                let count = take::<1>(&mut r)?[0];
                require!((1..=4).contains(&count) && len == 6 + 2 * u16::from(count));
                skip -= 1;
                scans = true;
                entropy = true;
                scan_data = false;
            }
            _ => {}
        }
        r.seek_relative(i64::from(skip))?;
    }
}

fn valid_ihdr(h: &[u8]) -> bool {
    let dimension = |n| (1..=0x7fff_ffff).contains(&n);
    dimension(be32(h))
        && dimension(be32(&h[4..]))
        && matches!(
            (h[9], h[8]),
            (0, 1 | 2 | 4 | 8 | 16) | (2 | 4 | 6, 8 | 16) | (3, 1 | 2 | 4 | 8)
        )
        && h[10..12] == [0, 0]
        && h[12] <= 1
}

pub(super) fn png(v: &View<'_>) -> Probe {
    let mut pos = 8;
    let (mut indexed, mut palette, mut pixels, mut after_data) = (false, false, false, false);
    for i in 0..MAX_RECORDS {
        let h = read::<8>(v, pos)?;
        let len = u64::from(be32(&h));
        let kind = &h[4..];
        require!(len <= 0x7fff_ffff && kind.iter().all(u8::is_ascii_alphabetic));
        require!((i == 0) == (kind == b"IHDR"));
        if pixels && kind != b"IDAT" {
            after_data = true
        }
        match kind {
            b"IHDR" => {
                require!(len == 13);
                let data = read::<13>(v, pos + 8)?;
                require!(valid_ihdr(&data));
                indexed = data[9] == 3;
            }
            b"PLTE" => {
                require!(!palette && !pixels && (3..=768).contains(&len) && len.is_multiple_of(3));
                palette = true;
            }
            b"IDAT" => {
                require!(!after_data && (!indexed || palette));
                pixels |= len != 0;
            }
            b"IEND" => require!(pixels && len == 0),
            _ => require!(kind[0].is_ascii_lowercase()),
        }
        let mut crc = crc32fast::Hasher::new();
        crc.update(kind);
        update_crc(v, pos + 8, len, &mut crc)?;
        pos += 8 + len;
        require!(crc.finalize() == be32(&read::<4>(v, pos)?));
        pos += 4;
        if kind == b"IEND" {
            return complete(v, pos, "png", Integrity::Checksum);
        }
    }
    Ok(None)
}

fn color_table(flags: u8) -> i64 {
    if flags & 128 != 0 {
        6 << (flags & 7)
    } else {
        0
    }
}

pub(super) fn gif(v: &View<'_>) -> Probe {
    // Bound speculative reads when many tiny GIFs are adjacent.
    let mut r = BufReader::with_capacity(512, v.clone());
    let h = take::<13>(&mut r)?;
    require!(le16(&h[6..]) > 0 && le16(&h[8..]) > 0);
    r.seek_relative(color_table(h[10]))?;
    let mut image = false;
    for _ in 0..MAX_RECORDS {
        let tag = take::<1>(&mut r)?[0];
        match tag {
            0x3b => {
                require!(image);
                return complete(v, r.stream_position()?, "gif", Integrity::Structural);
            }
            0x21 => {
                take::<1>(&mut r)?;
            }
            0x2c => {
                let d = take::<9>(&mut r)?;
                require!(le16(&d[4..]) > 0 && le16(&d[6..]) > 0);
                r.seek_relative(color_table(d[8]))?;
                require!((2..=8).contains(&take::<1>(&mut r)?[0]));
                image = true;
            }
            _ => return Ok(None),
        }
        let mut data = false;
        loop {
            let n = take::<1>(&mut r)?[0];
            if n == 0 {
                break;
            }
            data = true;
            r.seek_relative(i64::from(n))?;
        }
        require!(tag != 0x2c || data);
    }
    Ok(None)
}

pub(super) fn bmp(v: &View<'_>) -> Probe {
    let h = read::<26>(v, 0)?;
    let size = u64::from(le32(&h[2..]));
    let offset = u64::from(le32(&h[10..]));
    let dib = le32(&h[14..]);
    require!(h[6..10] == [0; 4] && offset >= 14 + u64::from(dib) && size > offset);
    let (w, height, planes, bits, compression) = match dib {
        12 => (
            u64::from(le16(&h[18..])),
            u64::from(le16(&h[20..])),
            le16(&h[22..]),
            le16(&h[24..]),
            0,
        ),
        40 | 52 | 56 | 64 | 108 | 124 => {
            let info = read::<8>(v, 26)?;
            let width = le32(&h[18..]);
            require!(width <= i32::MAX as u32);
            (
                u64::from(width),
                u64::from((le32(&h[22..]) as i32).unsigned_abs()),
                le16(&info),
                le16(&info[2..]),
                le32(&info[4..]),
            )
        }
        _ => return Ok(None),
    };
    require!(
        w > 0
            && height > 0
            && planes == 1
            && matches!(bits, 1 | 2 | 4 | 8 | 16 | 24 | 32)
            && compression <= 6
    );
    if matches!(compression, 0 | 3 | 6) {
        let stride = (w * u64::from(bits)).div_ceil(32) * 4;
        require!(height <= (size - offset) / stride);
    }
    complete(v, size, "bmp", Integrity::Structural)
}
