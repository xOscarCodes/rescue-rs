use super::*;

// BDB hash or B-tree metadata page, with a matching final page number.
pub(super) fn berkeley(v: &View<'_>) -> End {
    let ty = match little(v, 12)? {
        0x061561 => 8,
        0x053162 => 9,
        _ => return Ok(None),
    };
    let size = little(v, 20)?;
    let last = little(v, 32)?;
    if !(512..=65536).contains(&size)
        || !size.is_power_of_two()
        || last == 0
        || little(v, 8)? != 0
        || bytes::<1>(v, 25)? != [ty]
        || little(v, last * size + 8)? != last
    {
        return Ok(None);
    }
    within(v, (last + 1) * size)
}

// RFC 9636. V2 repeats the data with 64-bit times, followed by a TZ string.
pub(super) fn timezone(v: &View<'_>) -> End {
    let pre = bytes::<5>(v, 0)?;
    let mut p = 0;
    for width in [4, 8] {
        if bytes::<5>(v, p)? != pre {
            return Ok(None);
        }
        let ut = big(v, p + 20)?;
        let std = big(v, p + 24)?;
        let leaps = big(v, p + 28)?;
        let times = big(v, p + 32)?;
        let types = big(v, p + 36)?;
        let chars = big(v, p + 40)?;
        if !(1..=256).contains(&types)
            || chars == 0
            || (ut != 0 && ut != types)
            || (std != 0 && std != types)
            || ut > std
        {
            return Ok(None);
        }
        p += 44 + (width + 1) * times + 6 * types + chars;
        if bytes::<1>(v, p - 1)? != [0] {
            return Ok(None);
        }
        p += (width + 4) * leaps + std + ut;
        if pre[4] == 0 {
            return within(v, p);
        }
    }
    if bytes::<1>(v, p)? != *b"\n" {
        return Ok(None);
    }
    for i in 1..=1024 {
        match bytes::<1>(v, p + i)?[0] {
            b'\n' => return Ok(Some(p + i + 1)),
            32..=126 => (),
            _ => return Ok(None),
        }
    }
    Ok(None)
}

// Bud1 addresses are biased by four bytes. The low five bits encode log2(size).
pub(super) fn finder(v: &View<'_>) -> End {
    let root = big(v, 8)? + 4;
    let size = big(v, 12)?;
    let count = big(v, root)?;
    let toc = root + 8 + 4 * count.next_multiple_of(256);
    if !(3..=65536).contains(&count)
        || toc + 13 > root + size
        || bytes::<9>(v, toc)? != *b"\0\0\0\x01\x04DSDB"
    {
        return Ok(None);
    }
    let superblock = big(v, toc + 9)?;
    if !(1..count).contains(&superblock) {
        return Ok(None);
    }
    let mut blocks = Vec::new();
    let mut node = 0;
    for i in 0..count {
        let entry = big(v, root + 8 + i * 4)?;
        let len = 1u64 << (entry & 31);
        let start = entry & !31;
        if entry == 0 && i != 0 && i != superblock {
            continue;
        }
        if start == 0
            || !start.is_multiple_of(len)
            || len < 32
            || (i == 0 && (root != start + 4 || len != size))
        {
            return Ok(None);
        }
        if i == superblock {
            node = big(v, start + 4)?;
        }
        blocks.push((start + 4, start + 4 + len));
    }
    if !(1..count).contains(&node) || node == superblock || big(v, root + 8 + 4 * node)? == 0 {
        return Ok(None);
    }
    blocks.sort_unstable();
    let mut end = 0;
    for (start, stop) in blocks {
        if start < end {
            return Ok(None);
        }
        end = stop;
    }
    within(v, end)
}

// Stata 113/114. Validate descriptors before using these short signatures.
pub(super) fn stata(v: &View<'_>) -> End {
    let columns = u16::from_le_bytes(bytes(v, 4)?) as u64;
    let rows = little(v, 6)?;
    if columns == 0
        || columns > 32767
        || rows > i32::MAX as u64
        || bytes::<1>(v, 90)? != [0]
        || bytes::<1>(v, 108)? != [0]
    {
        return Ok(None);
    }
    let format_width = if bytes::<1>(v, 0)? == [113] { 12 } else { 49 };
    let mut labels = std::collections::BTreeSet::new();
    let mut width = 0;
    let names = 109 + columns;
    let formats = names + 33 * columns + 2 * (columns + 1);
    let label_names = formats + format_width * columns;
    for i in 0..columns {
        width += match bytes::<1>(v, 109 + i)?[0] {
            n @ 1..=244 => u64::from(n),
            251 => 1,
            252 => 2,
            253 | 254 => 4,
            255 => 8,
            _ => return Ok(None),
        };
        let name = bytes::<33>(v, names + 33 * i)?;
        if name[0] == 0 || !name.contains(&0) || bytes::<1>(v, formats + i * format_width)? != *b"%"
        {
            return Ok(None);
        }
        let label = bytes::<33>(v, label_names + 33 * i)?;
        if label[0] != 0 {
            labels.insert(label);
        }
    }
    let mut p = label_names + (33 + 81) * columns;
    for _ in 0..65536 {
        let tag = bytes::<1>(v, p)?[0];
        let len = little(v, p + 1)?;
        p += 5;
        if tag == 0 && len == 0 {
            p += rows * width;
            // A variable can share a label table. Writers can also include
            // tables with no referencing column, so check for those as well.
            for _ in 0..65536 {
                if p + 48 > v.len() {
                    return Ok((labels.is_empty() && p <= v.len()).then_some(p));
                }
                let length = little(v, p)?;
                let name = bytes::<33>(v, p + 4)?;
                let n = little(v, p + 40)?;
                let text = little(v, p + 44)?;
                if name[0] == 0 || !name.contains(&0) || length != 8 + n * 8 + text {
                    return Ok(labels.is_empty().then_some(p));
                }
                labels.remove(&name);
                p += 40 + length;
            }
            return Ok(None);
        }
        if tag != 1 || len == 0 {
            return Ok(None);
        }
        p += len;
    }
    Ok(None)
}

// SPSS system files, little-endian layout code 2. Case size counts 8-byte cells.
pub(super) fn spss(v: &View<'_>) -> End {
    let cells = little(v, 68)?;
    let compression = little(v, 72)?;
    let cases = little(v, 80)?;
    if little(v, 64)? != 2
        || !(1..=65536).contains(&cells)
        || compression > 1
        || cases > i32::MAX as u64
    {
        return Ok(None);
    }
    let mut p = 176;
    let mut vars = 0;
    let mut remaining_labels = 1_048_576;
    for _ in 0..131072 {
        match little(v, p)? {
            2 => {
                vars += 1;
                let label = little(v, p + 8)?;
                let missing = i32::from_le_bytes(bytes(v, p + 12)?);
                if label > 1 || !(-3..=3).contains(&missing) {
                    return Ok(None);
                }
                p += 32;
                if label == 1 {
                    p += 4 + little(v, p)?.next_multiple_of(4);
                }
                p += u64::from(missing.unsigned_abs()) * 8;
            }
            3 => {
                let n = little(v, p + 4)?;
                if n > remaining_labels {
                    return Ok(None);
                }
                remaining_labels -= n;
                p += 8;
                for _ in 0..n {
                    p += 8 + (1 + u64::from(bytes::<1>(v, p + 8)?[0])).next_multiple_of(8);
                }
            }
            4 => p += 8 + little(v, p + 4)? * 4,
            6 => p += 8 + little(v, p + 4)? * 80,
            7 => {
                let size = little(v, p + 8)?;
                let n = little(v, p + 12)?;
                if size == 0 || size > 65536 || n > (v.len() - (p + 16)) / size {
                    return Ok(None);
                }
                p += 16 + n * size;
            }
            999 if vars == cells && little(v, p + 4)? == 0 => {
                p += 8;
                let expected = cells * cases;
                if compression == 0 {
                    return within(v, p + 8 * expected);
                }
                let mut actual = 0;
                for _ in 0..1_048_576 {
                    let codes = bytes::<8>(v, p)?;
                    p += 8;
                    for code in codes {
                        match code {
                            0 => continue,
                            252 if actual == expected => return within(v, p),
                            252 => return Ok(None),
                            253 => p += 8,
                            _ => (),
                        }
                        actual += 1;
                        if actual > expected {
                            return Ok(None);
                        }
                    }
                }
                return Ok(None);
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}

// DICOM Part 10. File Meta Information is always Explicit VR Little Endian.
// Only inspect element headers and the transfer syntax identifier.
pub(super) fn dicom(v: &View<'_>) -> End {
    if bytes::<2>(v, 138)? != [4, 0] {
        return Ok(None);
    }
    let dataset = 144 + little(v, 140)?;
    let mut p = 144;
    let mut explicit = None;
    let mut previous = (2, 0);
    let mut declared = None;
    for _ in 0..65536 {
        let meta = p < dataset;
        if !meta && explicit.is_none() {
            return Ok(None);
        }
        let tag = (
            u16::from_le_bytes(bytes(v, p)?),
            u16::from_le_bytes(bytes(v, p + 2)?),
        );
        if tag <= previous || (tag.0 == 2) != meta {
            return Ok(None);
        }
        previous = tag;
        let vr = bytes::<2>(v, p + 4)?;
        let implicit = !meta && explicit == Some(false);
        let (head, len) = if implicit {
            (8, little(v, p + 4)?)
        } else {
            match &vr {
                b"OB" | b"OD" | b"OF" | b"OL" | b"OV" | b"OW" | b"SQ" | b"SV" | b"UC" | b"UN"
                | b"UR" | b"UT" | b"UV"
                    if bytes::<2>(v, p + 6)? == [0, 0] =>
                {
                    (12, little(v, p + 8)?)
                }
                b"AE" | b"AS" | b"AT" | b"CS" | b"DA" | b"DS" | b"DT" | b"FD" | b"FL" | b"IS"
                | b"LO" | b"LT" | b"PN" | b"SH" | b"SL" | b"SS" | b"ST" | b"TM" | b"UI" | b"UL"
                | b"US" => (8, u16::from_le_bytes(bytes(v, p + 6)?) as u64),
                _ => return Ok(None),
            }
        };
        p += head;
        if len % 2 != 0 || p + len > v.len() || (meta && p + len > dataset) {
            return Ok(None);
        }
        match tag {
            (2, 0x10) if vr == *b"UI" && len <= 64 => {
                let mut id = [0; 64];
                let uid = &mut id[..len as usize];
                v.read_at(p, uid)?;
                explicit = match uid.strip_suffix(&[0]).unwrap_or(uid) {
                    b"1.2.840.10008.1.2" => Some(false),
                    b"1.2.840.10008.1.2.1" => Some(true),
                    _ => return Ok(None),
                };
            }
            // Retired Length to End. Require the last element to end there.
            (8, 1) if (implicit || vr == *b"UL") && len == 4 => {
                declared = Some(p + len + little(v, p)?);
            }
            // Data Set Trailing Padding is terminal. Pixel Data alone isn't.
            (0xfffc, 0xfffc) if implicit || vr == *b"OB" => {
                return Ok(declared.is_none_or(|d| d == p + len).then_some(p + len));
            }
            _ => (),
        }
        p += len;
        if let Some(end) = declared {
            if end < p || end > v.len() || tag == (8, 1) && end == p {
                return Ok(None);
            }
            if p == end {
                return Ok(Some(end));
            }
        }
    }
    Ok(None)
}
