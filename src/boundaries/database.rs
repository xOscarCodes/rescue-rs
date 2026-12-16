//! SQL Server page-zero records, corroborated by a second on-disk structure.
use crate::View;
use std::io;

const PAGE: usize = 8192;

fn word(p: &[u8], at: usize) -> usize {
    u16::from_le_bytes(p[at..at + 2].try_into().unwrap()) as usize
}
fn dword(p: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(p[at..at + 4].try_into().unwrap())
}

fn checksum(p: &[u8]) -> u32 {
    p.as_chunks::<512>()
        .0
        .iter()
        .enumerate()
        .fold(0u32, |acc, (i, s)| {
            let skip = if i == 0 { dword(s, 60) } else { 0 };
            s.as_chunks::<4>()
                .0
                .iter()
                .fold(acc.rotate_left(1) ^ skip, |a, w| a ^ u32::from_le_bytes(*w))
        })
}

// Old torn-page protection replaces the two low bits of the last byte
// of each sector after the first. This includes the slot directory.
fn restore(p: &mut [u8]) -> bool {
    let saved = dword(p, 60);
    match word(p, 4) & 0x300 {
        0x200 => checksum(p) == saved,
        0x100 if matches!(saved & 3, 1 | 2) => {
            for i in 1..16 {
                let end = &mut p[(i + 1) * 512 - 1];
                if *end & 3 != saved as u8 & 3 {
                    return false;
                }
                *end = (*end & !3) | ((saved >> (i * 2)) as u8 & 3);
            }
            true
        }
        _ => false,
    }
}

fn slot_zero(p: &[u8]) -> Option<&[u8]> {
    let start = word(p, PAGE - 2);
    let end = word(p, 30);
    if start < 96 || end + 2 * word(p, 22) > PAGE {
        return None;
    }
    p.get(start..end)
}

fn file_pages(p: &mut [u8], id: usize) -> Option<u32> {
    if p[..4] != [1, 15, 0, 0]
        || p[8..22] != [0; 14]
        || word(p, 22) != id
        || dword(p, 24) != 99
        || dword(p, 32) != 0
        || word(p, 36) != id
        || !restore(p)
    {
        return None;
    }
    let row = slot_zero(p)?;
    if row.len() < 10 || row[..4] != [0x30, 0, 8, 0] {
        return None;
    }
    let cols = word(row, 8);
    if !(23..=64).contains(&cols) {
        return None;
    }
    let pos = 10 + cols.div_ceil(8);
    if row.len() < pos + 2 || row[10..pos].iter().any(|&b| b != 0) {
        return None;
    }
    let vars = word(row, pos);
    let data = pos + 2 + 2 * vars;
    if !(22..cols).contains(&vars) || row.len() < data {
        return None;
    }
    // All column end offsets are relative to this particular record.
    let mut prev = data;
    for i in 0..vars {
        let end = word(row, pos + 2 + 2 * i);
        if end < prev || end > row.len() || (i < 7 && end - prev != [16, 0, 2, 2, 4, 4, 4][i]) {
            return None;
        }
        prev = end;
    }
    if row[data..data + 16] == [0; 16]
        || word(row, data + 16) != id
        || word(row, data + 18) != 2 - id
    {
        return None;
    }
    Some(dword(row, data + 20))
}

pub(super) fn boundary(key: &str, v: &View<'_>) -> io::Result<Option<u64>> {
    let id = match key {
        "mdf" => 1,
        "ldf" => 2,
        _ => return Ok(None),
    };
    let mut p = [0; PAGE];
    v.read_at(0, &mut p)?;
    let Some(pages) = file_pages(&mut p, id) else {
        return Ok(None);
    };
    let size = u64::from(pages) * PAGE as u64;
    if size > v.len() || pages < 3 || pages > i32::MAX as u32 {
        return Ok(None);
    }
    if id == 2 {
        // VLF version 5 stores both byte length and absolute file offset.
        let mut pos = PAGE as u64;
        for _ in 0..4096 {
            if pos + 32 > size {
                return Ok(None);
            }
            let mut h = [0; 32];
            v.read_at(pos, &mut h)?;
            let len = u64::from_le_bytes(h[16..24].try_into().unwrap());
            if h[0] != 0xab
                || word(&h, 2) != 5
                || u64::from_le_bytes(h[24..].try_into().unwrap()) != pos
                || len < 8192
                || !len.is_multiple_of(512)
                || len > size - pos
            {
                return Ok(None);
            }
            pos += len;
            if pos == size {
                return Ok(Some(size));
            }
        }
        return Ok(None);
    }
    if pages < 16 || !pages.is_multiple_of(8) {
        return Ok(None);
    }
    v.read_at(9 * PAGE as u64, &mut p)?;
    if p[..2] != [1, 13] || dword(&p, 32) != 9 || word(&p, 36) != 1 || !restore(&mut p) {
        return Ok(None);
    }
    // sysprufiles clustered leaf. Require the live primary row to repeat
    // the count. Limit catalog search to the first 4 MiB.
    for n in 10..pages.min(512) {
        let offset = u64::from(n) * PAGE as u64;
        v.read_at(offset, &mut p[..40])?;
        if p[..2] != [1, 1]
            || p[3] != 0
            || word(&p, 6) != 1
            || dword(&p, 24) != 24
            || dword(&p, 32) != n
            || word(&p, 36) != 1
            || word(&p, 22) == 0
        {
            continue;
        }
        v.read_at(offset + 40, &mut p[40..])?;
        if !restore(&mut p) {
            return Ok(None);
        }
        if let Some(r) = slot_zero(&p)
            && r.len() >= 250
            && r[..4] == [0x30, 0, 248, 0]
            && dword(r, 4) == 1
            && dword(r, 8) == 1
            && dword(r, 12) == 1
            && word(r, 20) == 0
            && dword(r, 22) == pages
            && word(r, 248) == 31
        {
            return Ok(Some(size));
        }
        return Ok(None);
    }
    Ok(None)
}

#[cfg(test)]
mod tests;
