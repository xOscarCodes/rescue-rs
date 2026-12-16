//! Search contiguous candidates in bounded windows. An extent ends at the
//! first qualifying marker, plus the format's explicit trailing bytes.
use super::*;
use memchr::memmem;

pub(super) fn search(v: &View<'_>, rule: &Rule, tails: &[Tail]) -> Size {
    let mut start = (rule.offset + rule.magic.len()) as u64;
    match rule.key {
        "als" => {
            require!(&read::<13>(v, 11)? == b"\x0cLiveDocument");
            start = 24;
        }
        "arj" => {
            let h = read::<35>(v, 0)?;
            let len = le16(&h[2..]);
            require!((30..=2600).contains(&len) && h[6] <= h[5] && h[5] <= 12);
            require!(h[8] & 1 == 0 && h[10] == 2);
            let mut data = vec![0; len as usize];
            v.read_at(4, &mut data)?;
            require!(le32(&read::<4>(v, 4 + len)?) == crc32fast::hash(&data) as u64);
            start = 8 + len;
            if h[8] & 64 != 0 {
                let n = le32(&h[20..]);
                require!(n >= start);
                return Ok(Some(n));
            }
        }
        "asm" | "drw" | "frm" | "tph" => {
            require!(read::<4>(v, start)?.iter().all(|c| (32..=126).contains(c)));
            start += 4;
        }
        "axp" => start = 112,
        "bkf" => {
            let h = read::<52>(v, 0)?;
            require!(
                le16(&h[8..]) >= 52 && le64(&h[20..]) == 0 && le32(&h[36..]) == 0 && h[48] <= 2
            );
            start = 52;
        }
        "cwk" => {
            require!(le64(&read::<8>(v, 12)?) == 0 && be16(&read::<2>(v, 20)?) == 1);
            start = 22;
        }
        "e01" => {
            require!(le16(&read::<2>(v, 9)?) > 0);
            start = 13;
        }
        "gp5" => {
            require!(matches!(&read::<2>(v, 21)?, b"4." | b"5."));
            start = 23;
        }
        "njx" => {
            require!(&read::<6>(v, 6)? == b"NJStar");
            start = 12;
        }
        "rar" => {
            let Some(end) = rar_main(v, start)? else {
                return Ok(None);
            };
            start = end;
        }
        "tivo" => {
            require!(&read::<6>(v, 28)? == b"<?xml ");
            start = 34;
        }
        "wee" => {
            require!(&read::<11>(v, 26)? == b"\nonMetaData");
            start = 37;
        }
        "xz" => {
            let flags = read::<6>(v, 6)?;
            require!(matches!(flags[1], 0 | 1 | 4 | 10));
            require!(le32(&flags[2..]) == crc32fast::hash(&flags[..2]) as u64);
            start = 30;
        }
        _ => {}
    }
    let end = v.len().min(rule.max);
    if start >= end {
        return truncated();
    }
    // Don't merge two damaged/repeated candidates at a long distinctive
    // header. A marker such as WEEX may itself be identical to the header.
    let stop_on_header = rule.magic.len() >= 7 && tails.iter().all(|t| t.0 != rule.magic);
    let overlap = tails
        .iter()
        .map(|t| t.0.len())
        .max()
        .unwrap_or(1)
        .max(rule.magic.len())
        - 1;
    const STEP: usize = 64 * 1024;
    let mut buf = vec![0; STEP + overlap];
    let mut pos = start;
    while pos < end {
        let len = (end - pos).min(buf.len() as u64) as usize;
        let window = &mut buf[..len];
        v.read_at(pos, window)?;
        let next = if stop_on_header {
            memmem::find(window, rule.magic)
        } else {
            None
        };
        let bound = next.unwrap_or(STEP).min(STEP);
        let mut earliest = None;
        for &(marker, extra) in tails {
            for off in memmem::find_iter(window, marker).take_while(|o| *o < bound) {
                let after = pos + off as u64 + marker.len() as u64;
                if rule.key == "xz" && !xz_end(v, after)? {
                    continue;
                }
                let size = match rule.key {
                    "dxf" | "ps" | "asm" | "drw" | "frm" | "mfg" | "prt" | "tph" => {
                        let mut nl = [0; 2];
                        let n = (end - after).min(2) as usize;
                        v.read_at(after, &mut nl[..n])?;
                        after
                            + match nl {
                                [13, 10] => 2,
                                [10 | 13, _] => 1,
                                _ => 0,
                            }
                    }
                    _ => after + extra,
                };
                earliest = Some(earliest.map_or(size, |prev: u64| prev.min(size)));
                break;
            }
        }
        if earliest.is_some() {
            return Ok(earliest);
        }
        if next.is_some_and(|off| off < STEP) {
            return Ok(None);
        }
        pos += len.min(STEP) as u64;
    }
    if end == v.len() {
        truncated()
    } else {
        Ok(None)
    }
}

// RAR4 and RAR5 main headers use different length fields and CRC widths.
fn rar_main(v: &View<'_>, start: u64) -> Size {
    if start == 7 {
        let head = read::<7>(v, start)?;
        let len = le16(&head[5..]);
        require!(head[2] == 0x73 && head[3] & 0x80 == 0 && len >= 13);
        let mut bytes = vec![0; len as usize - 2];
        v.read_at(start + 2, &mut bytes)?;
        require!(le16(&head) == (crc32fast::hash(&bytes) & 0xffff) as u64);
        return Ok(Some(start + len));
    }
    let h = read::<8>(v, start)?;
    let mut len = 0;
    for i in 0..3 {
        let val = h[4 + i];
        len |= usize::from(val & 127) << (i * 7);
        if val & 128 == 0 {
            require!(len >= 3 && h[5 + i] == 1);
            let mut bytes = vec![0; len + i + 1];
            v.read_at(start + 4, &mut bytes)?;
            require!(le32(&h) == crc32fast::hash(&bytes) as u64);
            return Ok(Some(start + 4 + bytes.len() as u64));
        }
    }
    Ok(None)
}

// "YZ" is common in compressed data. Check both sets of flags, the footer
// checksum, the backward index displacement and index CRC before stopping.
fn xz_end(v: &View<'_>, end: u64) -> io::Result<bool> {
    if !end.is_multiple_of(4) {
        return Ok(false);
    }
    let tail = read::<12>(v, end - 12)?;
    let size = (le32(&tail[4..]) + 1) * 4;
    if size < 8
        || size > end - 24
        || le32(&tail) != crc32fast::hash(&tail[4..10]) as u64
        || read::<2>(v, 6)? != tail[8..10]
    {
        return Ok(false);
    }
    let mut pos = end - 12 - size;
    if read::<1>(v, pos)? != [0] {
        return Ok(false);
    }
    let mut crc = crc32fast::Hasher::new();
    let mut buf = [0; 8192];
    while pos < end - 16 {
        let count = (end - 16 - pos).min(buf.len() as u64) as usize;
        v.read_at(pos, &mut buf[..count])?;
        crc.update(&buf[..count]);
        pos += count as u64;
    }
    Ok(le32(&read::<4>(v, end - 16)?) == crc.finalize() as u64)
}
