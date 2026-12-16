use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn che(v: &View<'_>) -> Probe {
    let mut pos = 25;
    for _ in 0..RECORDS {
        if pos + 28 > v.len() {
            break;
        }
        let h = read::<28>(v, pos)?;
        let n = le32(&h[16..]);
        let next = pos + 28 + n;
        if h.starts_with(b"ConnectionInfo") {
            require!(next <= 100 << 20);
            return found(v, "che", next);
        }
        if n == 0 || next > v.len() || next > 100 << 20 {
            break;
        }
        pos = next;
    }
    require!(pos != 25);
    found(v, "che", pos)
}

pub(super) fn indd(v: &View<'_>) -> Probe {
    const MARK: [u8; 16] = 0xde39397951884b6c8e63eef8aee0dd38u128.to_be_bytes();
    const TRAILER: [u8; 16] = 0xfdcedb70f7864b4fa4d3c728b3417106u128.to_be_bytes();
    let a = read::<284>(v, 0)?;
    let b = read::<284>(v, 4096)?;
    let sequence = |p: &[u8]| u64::from_le_bytes(p[264..272].try_into().unwrap());
    let master = if sequence(&a) > sequence(&b) { &a } else { &b };
    require!(matches!(master[24], 1 | 2));
    let mut pos = le32(&master[280..]) * 4096;
    require!((8192..=LIMIT).contains(&pos));
    for _ in 0..RECORDS {
        if pos + 16 > v.len() || read::<16>(v, pos)? != MARK {
            return found(v, "indd", pos.next_multiple_of(4096));
        }
        let n = le32(&read::<4>(v, pos + 24)?);
        require!(read::<16>(v, pos + 32 + n)? == TRAILER);
        pos += 64 + n;
    }
    Ok(None)
}

pub(super) fn nk2(v: &View<'_>) -> Probe {
    let count = le32(&read::<4>(v, 12)?);
    let mut pos = 16;
    let mut left = RECORDS as u64;
    require!(count <= left);
    for _ in 0..count {
        let entries = le32(&read::<4>(v, pos)?);
        pos += 4;
        require!(entries <= left && pos + 16 * entries <= 100 << 20);
        left -= entries;
        for _ in 0..entries {
            let typ = le16(&read::<2>(v, pos)?);
            pos += 16;
            match typ {
                1 | 3 | 10 | 11 => (),
                31 | 258 => {
                    let n = le32(&read::<4>(v, pos)?);
                    require!(typ != 31 || n.is_multiple_of(2));
                    pos += 4 + n;
                    require!(pos <= 100 << 20)
                }
                _ => return Ok(None),
            }
        }
    }
    require!(pos + 12 <= 100 << 20);
    found(v, "nk2", pos + 12)
}

pub(super) fn pct(v: &View<'_>) -> Probe {
    let h = read::<40>(v, 512)?;
    let word = |i: usize| be16(&h[i..]);
    require!(
        word(2) == 0
            && word(4) == 0
            && word(30) == 0
            && (word(28) <= word(32) || word(34) <= word(32))
    );
    // QuickDraw's 16-bit length can wrap. Writers disagree on whether
    // to include the 512-byte prefix. Prefer a matching EndPic opcode.
    let size = word(0);
    let cap = v.len().min(ESTIMATE);
    for base in (0..=cap).step_by(65536) {
        for n in [base + size, base + 512 + size] {
            if n >= 554 && n <= cap && read::<2>(v, n - 2)? == [0, 255] {
                return found(v, "pct", n);
            }
        }
    }
    let min = size.max(552);
    require!(cap >= min);
    estimate(v, "pct", min + ((cap - min) & !65535))
}

pub(super) fn win(v: &View<'_>) -> Probe {
    let mut pos = 3;
    let end = v.len().min(ESTIMATE);
    let mut buf = vec![0; 16 << 10];
    while pos < end {
        let n = (end - pos).min(buf.len() as u64) as usize;
        v.read_at(pos, &mut buf[..n])?;
        let valid = match str::from_utf8(&buf[..n]) {
            Ok(_) => n,
            Err(e) => e.valid_up_to(),
        };
        if let Some(index) = buf[..valid]
            .iter()
            .position(|c| c.is_ascii_control() && !matches!(c, b'\t' | b'\r' | b'\n'))
        {
            pos += index as u64;
            break;
        }
        pos += valid as u64;
        // Re-read a split multibyte sequence at the next buffer start.
        if valid == 0 || n - valid > 3 {
            break;
        }
    }
    require!(pos >= 31);
    estimate(v, "win", pos)
}

pub(super) fn crw(v: &View<'_>) -> Probe {
    require!(v.len() >= 14);
    let h = read::<14>(v, 0)?;
    require!(&h[6..] == b"HEAPCCDR");
    let (u16, u32, tag) = match &h[..2] {
        b"II" => (
            le16 as fn(&[u8]) -> u64,
            le32 as fn(&[u8]) -> u64,
            b"\x0a\x30",
        ),
        b"MM" => (
            be16 as fn(&[u8]) -> u64,
            be32 as fn(&[u8]) -> u64,
            b"\x30\x0a",
        ),
        _ => return Ok(None),
    };
    // CIFF terminates the root heap with a directory and its relative
    // offset. Check the last record's position, since the two-byte tag
    // is common inside JPEG previews and the compressed sensor stream.
    let heap = u32(&h[2..]);
    require!(heap >= 14 && heap <= v.len());
    let mut pos = heap;
    let mut buf = vec![0; 64 << 10];
    while pos + 14 <= v.len().min(LIMIT) {
        let n = (v.len() - pos).min(buf.len() as u64) as usize;
        v.read_at(pos, &mut buf[..n])?;
        for i in memchr::memmem::find_iter(&buf[..n - 12], tag) {
            let dir = heap + u32(&buf[i + 10..]);
            let end = pos + i as u64 + 14;
            if dir + 16 <= end
                && (end - dir - 6).is_multiple_of(10)
                && dir + 6 + 10 * u16(&read::<2>(v, dir)?) == end
            {
                return found(v, "crw", end);
            }
        }
        pos += n as u64 - 13;
    }
    Err(io::ErrorKind::UnexpectedEof.into())
}

pub(super) fn raw(v: &View<'_>, key: &str) -> Probe {
    let h = read::<8>(v, 0)?;
    if &h[..4] == b"IIRS" {
        return estimate(v, key, ESTIMATE);
    }
    let mut pending = vec![le32(&h[4..])];
    let mut visited = BTreeSet::new();
    let mut end = 8;
    let mut pixels = false;
    let mut remaining = RECORDS as u64;
    while let Some(dir) = pending.pop() {
        require!(dir >= 8 && visited.len() < 128 && visited.insert(dir));
        let count = le16(&read::<2>(v, dir)?);
        require!((1..=4096).contains(&count));
        let mut table = vec![0; count as usize * 12 + 4];
        v.read_at(dir + 2, &mut table)?;
        end = end.max(dir + 2 + table.len() as u64);
        let mut fields = BTreeMap::new();
        for entry in table.as_chunks::<12>().0 {
            let tag = le16(entry);
            let typ = le16(&entry[2..]);
            let n = le32(&entry[4..]);
            let unit = match typ {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 | 13 => 4,
                5 | 10 | 12 => 8,
                _ => return Ok(None),
            };
            let len = n * unit;
            let offset = le32(&entry[8..]);
            if len > 4 {
                require!(offset >= 8);
                end = end.max(offset + len);
            }
            let child = matches!(tag, 330 | 33424 | 34665 | 34853 | 40965);
            if !child && !matches!(tag, 273 | 279 | 324 | 325 | 513 | 514 | 0xbcc0..=0xbcc3) {
                continue;
            }
            require!(matches!(typ, 3 | 4 | 13) && n != 0 && n <= remaining && n <= 65536);
            remaining -= n;
            let mut data = vec![0; len as usize];
            if len > 4 {
                v.read_at(offset, &mut data)?
            } else {
                data.copy_from_slice(&entry[8..8 + len as usize])
            }
            let parse = if unit == 2 { le16 } else { le32 };
            let values = data.chunks_exact(unit as usize).map(parse);
            if child {
                require!(pending.len() + n as usize <= 128);
                pending.extend(values.filter(|&p| p != 0));
            } else {
                require!(fields.insert(tag, values.collect::<Vec<u64>>()).is_none());
            }
        }
        for (offsets, counts) in [
            (273, 279),
            (324, 325),
            (513, 514),
            (0xbcc0, 0xbcc1),
            (0xbcc2, 0xbcc3),
        ] {
            match (fields.get(&offsets), fields.get(&counts)) {
                (None, None) => (),
                (Some(addrs), Some(sizes)) => {
                    require!(addrs.len() == sizes.len());
                    for (&addr, &size) in addrs.iter().zip(sizes) {
                        require!(addr >= 8 && size > 0);
                        end = end.max(addr + size);
                        pixels = true;
                    }
                }
                (Some(addrs), None) if key == "rw2" => {
                    for &addr in addrs {
                        require!(addr >= 8);
                        end = end.max(addr + 1);
                    }
                }
                _ => return Ok(None),
            }
        }
        let next = le32(&table[table.len() - 4..]);
        if next != 0 {
            pending.push(next)
        }
    }
    if key == "rw2" {
        // Panasonic's encrypted/proprietary planes can follow the last
        // addressable TIFF entry, so this is only a lower bound.
        if end > v.len() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        return estimate(v, key, ESTIMATE.max(end));
    }
    require!(pixels);
    found(v, key, end)
}

// AGD1 stores a type dictionary and an ordered table of type IDs immediately
// after the data area. See docs/remain.md for the format reference and limits.
fn freehand_index(bytes: &[u8]) -> Option<(BTreeMap<u16, bool>, usize, usize)> {
    let count = u16::from_be_bytes(bytes.get(..2)?.try_into().ok()?);
    if !(1..=1024).contains(&count) {
        return None;
    }
    let mut types = BTreeMap::new();
    let mut pos = 4;
    for _ in 0..count {
        let id = u16::from_be_bytes(bytes.get(pos..pos + 2)?.try_into().ok()?);
        pos += 4;
        // The first of the three zero-terminated fields names the type.
        for field in 0..3 {
            let text = bytes.get(pos..)?;
            let n = text.iter().take(256).position(|&c| c == 0)?;
            if field == 0 {
                let name = &text[..n];
                if name.is_empty() || !name.iter().all(u8::is_ascii_graphic) {
                    return None;
                }
                let known = matches!(
                    name,
                    b"Path" | b"Group" | b"Layer" | b"List" | b"CompositePath"
                );
                if types.insert(id, known).is_some() {
                    return None;
                }
            }
            pos += n + 1;
        }
    }
    let records = u32::from_be_bytes(bytes.get(pos..pos + 4)?.try_into().ok()?) as usize;
    (1..=RECORDS)
        .contains(&records)
        .then_some((types, pos + 4, records))
}

pub(super) fn freehand(v: &View<'_>, data_end: u64) -> Probe {
    let fallback = || estimate(v, "fh5", data_end + 4096);
    let mut dictionary = vec![0; (v.len() - data_end).min(65536) as usize];
    v.read_at(data_end, &mut dictionary)?;
    let Some((types, offset, count)) = freehand_index(&dictionary) else {
        return fallback();
    };
    let mut pos = data_end + offset as u64;
    let end = pos + 2 * count as u64;
    if end < 4096 || end > v.len() {
        return fallback();
    }
    let mut recognized = false;
    let mut buffer = [0; 8192];
    while pos < end {
        let n = (end - pos).min(buffer.len() as u64) as usize;
        v.read_at(pos, &mut buffer[..n])?;
        for &id in buffer[..n].as_chunks::<2>().0 {
            let Some(&known) = types.get(&u16::from_be_bytes(id)) else {
                return fallback();
            };
            recognized |= known;
        }
        pos += n as u64;
    }
    if recognized {
        found(v, "fh5", end)
    } else {
        fallback()
    }
}
