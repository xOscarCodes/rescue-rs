//! Record walkers and variable-length layouts for the audited registrations.
use super::*;

const MAX_RECORDS: u64 = 1_000_000;
const MAX_SIZE: u64 = (1 << 41) - 1;

fn decimal(bytes: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(bytes).ok()?.trim();
    text.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| text.parse().ok())?
}

// For record streams with no global length or terminator, retain exactly the
// consecutive complete records. None means a different record type, zero a
// malformed record. A recognized record extending past the view is partial.
fn records<const N: usize>(
    v: &View<'_>,
    mut pos: u64,
    min_count: u64,
    mut length: impl FnMut(&[u8; N]) -> Option<u64>,
) -> Size {
    for index in 0..MAX_RECORDS {
        if v.len().saturating_sub(pos) < N as u64 {
            return if index < min_count {
                truncated()
            } else {
                Ok(Some(pos))
            };
        }
        let Some(len) = length(&read::<N>(v, pos)?) else {
            return Ok((index >= min_count).then_some(pos));
        };
        require!((N as u64..=MAX_SIZE - pos).contains(&len));
        pos += len;
        if pos > v.len() {
            return truncated();
        }
    }
    Ok(None)
}

pub(super) fn a(v: &View<'_>) -> Size {
    records(v, 8, 1, |h: &[u8; 60]| {
        if &h[58..] != b"`\n" {
            return None;
        }
        let Some(len) = decimal(&h[48..58]) else {
            return Some(0);
        };
        Some(60 + len + (len & 1))
    })
}

pub(super) fn ab(v: &View<'_>) -> Size {
    records(v, 0, 1, |h: &[u8; 8]| {
        (&h[..2] == b"LJ" && h[3] == 0).then(|| be32(&h[4..]))
    })
}

pub(super) fn abr(v: &View<'_>) -> Size {
    // file_abr.c header_check_abr requires another 8BIM record whenever
    // its header would start before byte 512 - 12 of the first sector.
    let end = records(v, 4, 1, |h: &[u8; 12]| {
        (&h[..4] == b"8BIM").then(|| 12 + be32(&h[8..]))
    })?;
    Ok(end.filter(|&n| n >= 512 - 12))
}

pub(super) fn bld(v: &View<'_>) -> Size {
    let h = read::<5>(v, 7)?;
    let width = match h[0] {
        b'_' => 20,
        b'-' => 24,
        _ => return Ok(None),
    };
    let endian = match h[1] {
        b'v' => le32,
        b'V' => be32,
        _ => return Ok(None),
    };
    require!(h[2..].iter().all(u8::is_ascii_digit));
    let mut pos = 12;
    for _ in 0..MAX_RECORDS {
        let block = read::<8>(v, pos)?;
        let len = endian(&block[4..]);
        if &block[..4] == b"ENDB" {
            require!(pos > 12 && len == 0);
            return Ok(Some(pos + width));
        }
        require!(block[0].is_ascii_graphic() && len < 1 << 31);
        pos += width + len;
    }
    Ok(None)
}

pub(super) fn bpg(v: &View<'_>) -> Size {
    // BPG ue7 uses seven payload bits per byte, high group first.
    fn value(v: &View<'_>, pos: &mut u64) -> Size {
        let mut n = 0;
        for _ in 0..5 {
            let c = read::<1>(v, *pos)?[0];
            *pos += 1;
            n = n * 128 + u64::from(c & 127);
            require!(n <= u32::MAX as u64);
            if c & 128 == 0 {
                return Ok(Some(n));
            }
        }
        Ok(None)
    }
    let flags = read::<2>(v, 4)?;
    let pixel_format = flags[0] >> 5;
    let color_space = flags[1] >> 4;
    require!(pixel_format <= 5 && flags[0] & 15 <= 6);
    // BPG §3.2 reserves color spaces 5–15 and requires zero for grayscale.
    require!(color_space <= 4 && (pixel_format != 0 || color_space == 0));
    let mut pos = 6;
    for _ in 0..2 {
        require!(value(v, &mut pos)?.is_some_and(|x| x > 0));
    }
    let Some(payload) = value(v, &mut pos)? else {
        return Ok(None);
    };
    // A zero length means "until EOF", which is unknown on a raw image.
    require!(payload > 0);
    if flags[1] & 8 != 0 {
        let Some(extra) = value(v, &mut pos)? else {
            return Ok(None);
        };
        pos += extra;
    }
    Ok(Some(pos + payload))
}

pub(super) fn clip(v: &View<'_>) -> Size {
    let declared = be64(&read::<8>(v, 8)?);
    require!((25..=1 << 32).contains(&declared));
    let mut pos = 24;
    for _ in 0..MAX_RECORDS {
        let chunk = read::<16>(v, pos)?;
        let n = be64(&chunk[8..]);
        require!(&chunk[..4] == b"CHNK" && n < 1 << 32);
        pos += 16 + n;
        if n == 0 {
            return Ok((pos >= declared).then_some(pos));
        }
    }
    Ok(None)
}

pub(super) fn dst(v: &View<'_>) -> Size {
    require!(&read::<3>(v, 0)? == b"LA:" && &read::<4>(v, 30)? == b"\rCO:");
    Ok(decimal(&read::<7>(v, 23)?)
        .filter(|&n| n != 0)
        .map(|n| 512 + 3 * n))
}

pub(super) fn elf(v: &View<'_>) -> Size {
    // Compute the union of the ELF header, both tables, file-backed sections
    // and file-backed segments. Ignore SHT_NOBITS memory-only data.
    let ident = read::<16>(v, 0)?;
    let wide = ident[4] == 2;
    let (u16, u32, u64) = if ident[5] == 1 {
        (
            le16 as fn(&[u8]) -> u64,
            le32 as fn(&[u8]) -> u64,
            le64 as fn(&[u8]) -> u64,
        )
    } else {
        (be16 as _, be32 as _, be64 as _)
    };
    let word = if wide { u64 } else { u32 };
    let hsize = if wide { 64 } else { 52 };
    let mut h = [0; 64];
    v.read_at(0, &mut h[..hsize])?;
    require!(ident[6] == 1 && u32(&h[20..]) == 1 && u16(&h[18..]) > 0);
    let fields = if wide { 52 } else { 40 };
    let mut end = hsize as u64;
    require!(u16(&h[fields..]) == end);
    let ph = word(&h[if wide { 32 } else { 28 }..]);
    let sh = word(&h[if wide { 40 } else { 32 }..]);
    require!(ph != 0 || sh != 0);
    for (section, table, expected, field) in [
        (false, ph, if wide { 56 } else { 32 }, fields + 2),
        (true, sh, if wide { 64 } else { 40 }, fields + 6),
    ] {
        let stride = u16(&h[field..]);
        let count = u16(&h[field + 2..]);
        if table == 0 {
            require!(count == 0);
            continue;
        }
        require!(table >= hsize as u64 && table < MAX_SIZE && stride == expected && count > 0);
        end = end.max(table + stride * count);
        if end > v.len() {
            return truncated();
        }
        for i in 0..count {
            let mut entry = [0; 64];
            v.read_at(table + i * stride, &mut entry[..stride as usize])?;
            let (offset, len) = if section {
                if matches!(u32(&entry[4..]), 0 | 8) {
                    continue;
                }
                if wide { (24, 32) } else { (16, 20) }
            } else {
                if u32(&entry) == 0 {
                    continue;
                }
                if wide { (8, 32) } else { (4, 16) }
            };
            let (p, n) = (word(&entry[offset..]), word(&entry[len..]));
            if n != 0 {
                require!(p <= MAX_SIZE && n <= MAX_SIZE - p);
                end = end.max(p + n);
            }
        }
    }
    Ok(Some(end))
}

pub(super) fn emf(v: &View<'_>) -> Size {
    let h = read::<88>(v, 0)?;
    let total = le32(&h[48..]);
    let count = le32(&h[52..]);
    let mut pos = le32(&h[4..]);
    require!(le32(&h) == 1 && pos >= 88 && pos.is_multiple_of(4) && le16(&h[58..]) == 0);
    require!((2..=MAX_RECORDS).contains(&count) && pos + 8 * (count - 1) <= total);
    for i in 1..count {
        let rec = read::<8>(v, pos)?;
        let kind = le32(&rec);
        let len = le32(&rec[4..]);
        require!(kind != 0 && len >= 8 && len.is_multiple_of(4) && pos + len <= total);
        pos += len;
        if kind == 14 {
            return Ok((pos == total && i + 1 == count).then_some(total));
        }
    }
    Ok(None)
}

pub(super) fn evt(v: &View<'_>) -> Size {
    require!(le32(&read::<4>(v, 44)?) == 48);
    records(v, 48, 1, |h: &[u8; 8]| {
        let tag = le32(&h[4..]);
        (matches!(tag, 0x11111111 | 0x22222222 | 0x33333333 | 0x44444444) || &h[4..] == b"LfLe")
            .then(|| le32(h))
    })
}

pub(super) fn fbx(v: &View<'_>) -> Size {
    // A run of zeroes alone is unreliable in FBX. Follow the absolute offsets
    // of top-level nodes to the null record and verify the final binary magic.
    const END: &[u8] = b"\xf8\x5a\x8c\x6a\xde\xf5\xd9\x7e\xec\xe9\x0c\xe3\x75\x8f\x29\x0b";
    require!(read::<3>(v, 20)? == [0, 26, 0]);
    let version = le32(&read::<4>(v, 23)?);
    require!((6000..=7999).contains(&version));
    let width = if version >= 7500 { 25 } else { 13 };
    let mut pos = 27;
    for _ in 0..MAX_RECORDS {
        let mut h = [0; 25];
        v.read_at(pos, &mut h[..width])?;
        if h == [0; 25] {
            require!(pos > 27);
            pos += width as u64;
            let mut tail = [0; 192];
            let n = (v.len() - pos).min(tail.len() as u64) as usize;
            v.read_at(pos, &mut tail[..n])?;
            if let Some(offset) = memchr::memmem::find(&tail[..n], END) {
                require!(offset >= 144);
                return Ok(Some(pos + offset as u64 + END.len() as u64));
            }
            return if n < tail.len() {
                truncated()
            } else {
                Ok(None)
            };
        }
        let end = if width == 25 { le64(&h) } else { le32(&h) };
        require!(end >= pos + width as u64 + h[width - 1] as u64 && end <= MAX_SIZE);
        pos = end;
    }
    Ok(None)
}

pub(super) fn fcs(v: &View<'_>) -> Size {
    let h = read::<58>(v, 0)?;
    let field = |offset: usize| {
        let bytes = &h[offset..offset + 8];
        if bytes == b"        " {
            Some(0)
        } else {
            decimal(bytes)
        }
    };
    let mut end = 0;
    for offset in [10, 26, 42] {
        let (Some(start), Some(last)) = (field(offset), field(offset + 8)) else {
            return Ok(None);
        };
        require!(start <= last && (start >= 58 || last == 0));
        if offset == 10 {
            require!(start > 0);
        }
        end = end.max(last);
    }
    let start = field(10).unwrap();
    let len = field(18).unwrap() - start + 1;
    require!((2..=1024 * 1024).contains(&len));
    let mut text = vec![0; len as usize];
    v.read_at(start, &mut text)?;
    let delim = text[0];
    let mut parts = text[1..].split(|&b| b == delim);
    let mut data = field(34).unwrap();
    while let (Some(key), Some(value)) = (parts.next(), parts.next()) {
        if matches!(key, b"$ENDDATA" | b"$ENDANALYSIS" | b"$ENDSTEXT") {
            let Some(n) = decimal(value) else {
                return Ok(None);
            };
            require!(n < MAX_SIZE);
            if key == b"$ENDDATA" {
                data = n;
            }
            end = end.max(n);
        }
    }
    require!(data > 0);
    // FCS reserves eight bytes for the CRC beyond the inclusive end address.
    Ok(Some(end + 9))
}

pub(super) fn fit(v: &View<'_>) -> Size {
    let h = read::<12>(v, 0)?;
    let size = le32(&h[4..]);
    require!((12..=64).contains(&h[0]) && (1..=2).contains(&(h[1] >> 4)) && size > 0);
    Ok(Some(
        size + u64::from(h[0]) + if h[0] >= 14 { 2 } else { 0 },
    ))
}

pub(super) fn fs(v: &View<'_>) -> Size {
    let mut pos = 4;
    for _ in 0..MAX_RECORDS {
        if v.len() - pos < 23 {
            return Ok((pos > 4).then_some(pos));
        }
        let h = read::<23>(v, pos)?;
        let n = be64(&h[8..]);
        let min = 23 + be16(&h[17..]) + be16(&h[19..]) + be16(&h[21..]);
        if !(min..=MAX_SIZE).contains(&n) || !matches!(h[16], b' ' | b'p' | b'c' | b'u') {
            return Ok((pos > 4).then_some(pos));
        }
        require!(be64(&read::<8>(v, pos + n)?) == n);
        pos += 8 + n;
    }
    Ok(None)
}

pub(super) fn hdf5(v: &View<'_>) -> Size {
    let h = read::<16>(v, 0)?;
    let (base, width, lengths) = match h[8] {
        0 => (24, h[13], h[14]),
        1 => (28, h[13], h[14]),
        2 | 3 => (12, h[9], h[10]),
        _ => return Ok(None),
    };
    require!(matches!(width, 4 | 8) && matches!(lengths, 4 | 8));
    let at = |pos| -> io::Result<u64> {
        if width == 8 {
            Ok(le64(&read::<8>(v, pos)?))
        } else {
            Ok(le32(&read::<4>(v, pos)?))
        }
    };
    let width = u64::from(width);
    let end = at(base + width * 2)?;
    require!(at(base)? == 0 && end >= base + width * 4);
    Ok(Some(end))
}

pub(super) fn iso(v: &View<'_>) -> Size {
    let h = read::<132>(v, 32768)?;
    let blocks = le32(&h[80..]);
    let unit = le16(&h[128..]);
    require!(h[6] == 1 && blocks == be32(&h[84..]) && unit == be16(&h[130..]));
    require!(matches!(unit, 512 | 1024 | 2048) && blocks * unit >= 34816);
    Ok(Some(blocks * unit))
}

pub(super) fn journal(v: &View<'_>) -> Size {
    let h = read::<104>(v, 0)?;
    let header = le64(&h[88..]);
    let arena = le64(&h[96..]);
    require!(h[9..12] == [0; 3] && h[16] <= 2 && h[17..24] == [0; 7]);
    require!((272..=MAX_SIZE).contains(&header) && header.is_multiple_of(8));
    Ok(header.checked_add(arena))
}

pub(super) fn lnk(v: &View<'_>) -> Size {
    let h = read::<76>(v, 0)?;
    let flags = le32(&h[20..]);
    require!(h[66..] == [0; 10]);
    let mut pos = 76;
    if flags & 1 != 0 {
        pos += 2 + le16(&read::<2>(v, pos)?);
    }
    if flags & 2 != 0 {
        let len = le32(&read::<4>(v, pos)?);
        require!((28..=1 << 20).contains(&len));
        pos += len;
    }
    for bit in 2..=6 {
        if flags & (1 << bit) != 0 {
            let chars = le16(&read::<2>(v, pos)?);
            pos += 2 + chars * if flags & 128 != 0 { 2 } else { 1 };
        }
    }
    for _ in 0..4096 {
        require!(pos <= (1 << 20) - 4);
        let n = le32(&read::<4>(v, pos)?);
        if n < 4 {
            return Ok(Some(pos + 4));
        }
        require!(n >= 8);
        pos += n;
    }
    Ok(None)
}

pub(super) fn mdp(v: &View<'_>) -> Size {
    let sizes = read::<8>(v, 12)?;
    Ok(Some(20 + le32(&sizes) + le32(&sizes[4..])))
}

pub(super) fn mrw(v: &View<'_>) -> Size {
    let h = read::<33>(v, 0)?;
    let header = be32(&h[4..]) + 8;
    let pixels = be16(&h[24..]) * be16(&h[26..]);
    require!(&h[8..12] == b"\0PRD" && header >= 33 && pixels > 0 && matches!(h[32], 12 | 16));
    Ok(Some(header + (pixels * h[32] as u64).div_ceil(8)))
}

// NES 2.0 uses a 12-bit bank count or a size in bytes encoded as
// 2^exponent * odd multiplier. PRG and CHR choose independently.
fn rom_bytes(low: u8, high: u8, bank: u64) -> Option<u64> {
    if high == 15 {
        (1_u64 << (low >> 2)).checked_mul(u64::from(2 * (low & 3) + 1))
    } else {
        Some(((u64::from(high) << 8) | u64::from(low)) * bank)
    }
}

pub(super) fn nes(v: &View<'_>) -> Size {
    let h = read::<16>(v, 0)?;
    let trainer = if h[6] & 4 == 0 { 0 } else { 512 };
    let upper = if h[7] & 12 == 8 {
        // Byte 14 can indicate additional ROMs of unspecified lengths.
        // Without their boundaries even a valid PRG/CHR sum is incomplete.
        require!(h[12] & 0xfc == 0 && h[14] == 0 && h[15] & 0xc0 == 0);
        require!(match h[7] & 3 {
            1 => true,              // VS System
            3 => h[13] & 0xf0 == 0, // Extended console type
            _ => h[13] == 0,
        });
        h[9]
    } else {
        0
    };
    let Some(prg) = rom_bytes(h[4], upper & 15, 16384) else {
        return Ok(None);
    };
    require!(prg > 0);
    Ok(rom_bytes(h[5], upper >> 4, 8192)
        .and_then(|chr| prg.checked_add(chr))
        .and_then(|size| size.checked_add(16 + trainer)))
}

pub(super) fn oci(v: &View<'_>) -> Size {
    records(v, 0, 2, |h: &[u8; 8]| {
        (h[0] == b'O' && h[1..4].iter().all(u8::is_ascii_uppercase)).then(|| 8 + le32(&h[4..]))
    })
}

pub(super) fn par2(v: &View<'_>) -> Size {
    let id = read::<16>(v, 32)?;
    records(v, 0, 1, |h: &[u8; 64]| {
        if &h[..8] != b"PAR2\0PKT" || h[32..48] != id {
            return None;
        }
        let n = le64(&h[8..]);
        if &h[48..56] != b"PAR 2.0\0" || !n.is_multiple_of(4) {
            return Some(0);
        }
        Some(n)
    })
}

pub(super) fn pcap(v: &View<'_>) -> Size {
    let h = read::<24>(v, 0)?;
    let snaplen = le32(&h[16..]);
    let version = (le16(&h[4..]), le16(&h[6..]));
    require!((1..=262144).contains(&snaplen) && version.1 <= 4);
    records(v, 24, 1, |p: &[u8; 16]| {
        // libpcap stored original length first before 2.3. Both orders
        // occur in 2.3, but 2.4 must never exceed the on-wire length.
        let (a, b) = (le32(&p[8..]), le32(&p[12..]));
        let (n, original) = if version < (2, 3) || (version == (2, 3) && a > b) {
            (b, a)
        } else {
            (a, b)
        };
        (n > 0 && n <= snaplen && n <= original && le32(&p[4..]) < 1_000_000).then_some(16 + n)
    })
}

pub(super) fn psp(v: &View<'_>) -> Size {
    require!(le16(&read::<2>(v, 32)?) >= 4);
    records(v, 36, 1, |h: &[u8; 10]| {
        (&h[..4] == b"~BK\0").then(|| 10 + le32(&h[6..]))
    })
}

pub(super) fn pst(v: &View<'_>) -> Size {
    if &read::<4>(v, 0)? != b"!BDN" {
        let n = le32(&read::<4>(v, 124)?);
        return Ok((n >= 128).then_some(n));
    }
    let h = read::<12>(v, 0)?;
    require!(&h[8..10] == b"SM");
    match le16(&h[10..]) {
        14 | 15 => {
            let n = le32(&read::<4>(v, 168)?);
            Ok((n >= 461).then_some(n))
        }
        23 | 36 => {
            let n = le64(&read::<8>(v, 184)?);
            Ok((n >= 513).then_some(n))
        }
        _ => Ok(None),
    }
}

pub(super) fn qbb(v: &View<'_>) -> Size {
    if le32(&read::<4>(v, 4)?) == 0x56 {
        require!(&read::<4>(v, 96)? == b"MAUI");
        return Ok(Some((le32(&read::<4>(v, 52)?) + 1) * 1024));
    }
    require!(le16(&read::<2>(v, 14)?) == 0x8645);
    let mut pos = 0;
    let mut data = 0;
    for _ in 0..4096 {
        let h = read::<8>(v, pos)?;
        if le16(&h) != 0x8645 {
            return Ok((data > 0).then_some(pos + data));
        }
        let len = le16(&h[4..]);
        if le16(&h[2..]) == 2 {
            require!(len >= 10);
            data = le32(&read::<4>(v, pos + 14)?);
        }
        pos += 8 + len;
    }
    Ok(None)
}

pub(super) fn ra(v: &View<'_>) -> Size {
    let h = read::<22>(v, 0)?;
    let size = match be16(&h[4..]) {
        3 => 8 + be16(&h[6..]) + be32(&h[18..]),
        4 if &h[8..12] == b".ra4" => 40 + be16(&h[18..]) + be32(&h[12..]),
        _ => return Ok(None),
    };
    Ok((size >= 22).then_some(size))
}

pub(super) fn sp3(v: &View<'_>) -> Size {
    let h = read::<1312>(v, 0)?;
    require!(
        (1961..=2099).contains(&le16(&h[8..]))
            && (1..=12).contains(&h[10])
            && (1..=31).contains(&h[11])
    );
    let mut end = 10240;
    for pos in (700..=1300).step_by(20) {
        // These positions are one-based.
        let offset = le32(&h[pos..]);
        let len = le32(&h[pos + 4..]);
        if len > 0 {
            require!(offset > 0);
            end = end.max(offset + len - 1);
        }
    }
    Ok(Some(end))
}

pub(super) fn spe(v: &View<'_>) -> Size {
    let h = read::<4100>(v, 0)?;
    let unit = match le16(&h[108..]) {
        0 | 1 => 4,
        2 | 3 => 2,
        _ => return Ok(None),
    };
    let frames = le32(&h[1446..]);
    let pixels = le16(&h[42..]) * le16(&h[656..]);
    require!(h[4098..] == [85, 85] && pixels > 0 && frames > 0 && frames <= i32::MAX as u64);
    Ok((pixels * frames)
        .checked_mul(unit)
        .and_then(|n| n.checked_add(4100)))
}

pub(super) fn ttf(v: &View<'_>) -> Size {
    let h = read::<12>(v, 0)?;
    let count = be16(&h[4..]);
    require!(count > 0 && count <= 4095);
    let selector = count.ilog2();
    let range = 16 << selector;
    require!(
        be16(&h[8..]) == selector as u64
            && be16(&h[6..]) == range
            && 16 * count == range + be16(&h[10..])
    );
    let mut end = 12 + count * 16;
    let mut head = false;
    for i in 0..count {
        let table = read::<16>(v, 12 + i * 16)?;
        let pos = be32(&table[8..]);
        let n = be32(&table[12..]);
        require!(pos >= 12 + count * 16 && pos.is_multiple_of(4));
        if &table[..4] == b"head" {
            require!(n >= 54 && be32(&read::<4>(v, pos + 12)?) == 0x5f0f3cf5);
            head = true;
        }
        end = end.max(pos + n);
    }
    require!(head);
    let pad = end.next_multiple_of(4) - end;
    if end + pad <= v.len() {
        let mut bytes = [0; 3];
        v.read_at(end, &mut bytes[..pad as usize])?;
        if bytes == [0; 3] {
            end += pad;
        }
    }
    Ok(Some(end))
}

pub(super) fn vdi(v: &View<'_>) -> Size {
    let h = read::<392>(v, 0)?;
    let data = le32(&h[344..]);
    let block = le32(&h[376..]);
    let extra = le32(&h[380..]);
    let count = le32(&h[384..]);
    let used = le32(&h[388..]);
    require!(le32(&h[68..]) == 0x10001 && data >= 512 && block.is_power_of_two());
    require!(count > 0 && used <= count && data >= le32(&h[340..]) + count * 4);
    let stored = match le32(&h[76..]) {
        1 => used,
        2 => count,
        _ => return Ok(None),
    };
    Ok(stored
        .checked_mul(block + extra)
        .and_then(|n| n.checked_add(data)))
}

pub(super) fn wad(v: &View<'_>) -> Size {
    let h = read::<12>(v, 0)?;
    let count = le32(&h[4..]);
    let index = le32(&h[8..]);
    require!(index >= 12 && (1..=MAX_RECORDS).contains(&count));
    let mut end = index + count * 16;
    if end > v.len() {
        return truncated();
    }
    for i in 0..count {
        let lump = read::<16>(v, index + i * 16)?;
        let pos = le32(&lump);
        let n = le32(&lump[4..]);
        require!(lump[8].is_ascii_graphic());
        if n > 0 {
            require!(pos >= 12 && (pos + n <= index || pos >= index + count * 16));
            end = end.max(pos + n);
        }
    }
    Ok(Some(end))
}

pub(super) fn wim(v: &View<'_>) -> Size {
    let h = read::<208>(v, 0)?;
    let start = le32(&h[8..]);
    require!(start >= 208);
    let mut end = start;
    for field in [48, 72, 96, 124] {
        let len = le64(&h[field..]) & 0x00ff_ffff_ffff_ffff;
        let pos = le64(&h[field + 8..]);
        if len > 0 {
            require!(pos >= start && pos <= MAX_SIZE && len <= MAX_SIZE - pos);
            end = end.max(pos + len);
        }
    }
    Ok((end > start).then_some(end))
}

pub(super) fn wmf(v: &View<'_>) -> Size {
    let pos = if le32(&read::<4>(v, 0)?) == 0x9ac6cdd7 {
        require!(le32(&read::<4>(v, 16)?) == 0);
        22
    } else {
        0
    };
    let h = read::<18>(v, pos)?;
    let size = le32(&h[6..]) * 2;
    let objects = le16(&h[10..]);
    let record = le32(&h[12..]) * 2;
    require!((1..=2).contains(&le16(&h)) && le16(&h[2..]) == 9);
    require!(size >= 24 && objects > 0 && record + objects - 1 < size);
    require!(read::<6>(v, pos + size - 6)? == [3, 0, 0, 0, 0, 0]);
    Ok(Some(pos + size))
}
