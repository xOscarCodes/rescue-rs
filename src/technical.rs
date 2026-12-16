//! PhotoRec technical formats. The catalog has already matched each family's
//! magic (sometimes at a large displacement, e.g. InnoDB).
use crate::{Extent, Integrity, View};
use std::io;

#[cfg(test)]
mod tests;

type Probe = io::Result<Option<Extent>>;
const ESTIMATE: u64 = 16 << 20;

fn read<const N: usize>(v: &View<'_>, pos: u64) -> io::Result<[u8; N]> {
    let mut data = [0; N];
    v.read_at(pos, &mut data)?;
    Ok(data)
}

fn extent(v: &View<'_>, extension: &str, size: u64, integrity: Integrity) -> Probe {
    if size > v.len() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok((size > 0).then(|| Extent {
        size,
        extension: extension.into(),
        integrity,
    }))
}

pub(crate) fn probe(key: &str, v: &View<'_>) -> Probe {
    match key {
        "xm" => return xm(v),
        "x4a" => return yamaha(v),
        "wdp" => return wdp(v),
        "xfs" => return xfs(v),
        _ => {}
    }
    let mut data = [0; 512];
    let limit = match key {
        "3dm" | "dbn" => 512,
        "myi" => 6,
        "z2d" => 74,
        _ => 128,
    };
    let b = &mut data[..v.len().min(limit) as usize];
    v.read_at(0, b)?;
    let Some((extension, mut minimum)) = classify(key, b) else {
        return Ok(None);
    };
    match key {
        "ibd" => {
            if read::<8>(v, 0xc070)? != *b"supremum" {
                return Ok(None);
            }
        }
        "reg" if b.starts_with(b"CREG") => {
            let pos = u32::from_le_bytes(b[8..12].try_into().unwrap()) as u64;
            if pos < 32 || pos + 4 > v.len() || read::<4>(v, pos)? != *b"RGDB" {
                return Ok(None);
            }
            minimum = minimum.max(pos + 4);
        }
        "fob" => {
            // The registered prefixes (e.g. "Table ") are ordinary prose.
            let mut header = vec![0; v.len().min(65536) as usize];
            v.read_at(0, &mut header)?;
            if memchr::memmem::find(&header, b"NAVNL").is_none()
                && memchr::memmem::find(&header, b"NAVW").is_none()
            {
                return Ok(None);
            }
        }
        _ => {}
    }
    let cap = match key {
        "exs" => 1 << 20,
        "mat" | "ptb" => 10 << 20,
        _ => ESTIMATE.max(minimum),
    };
    extent(
        v,
        extension,
        v.len().min(cap).max(minimum),
        Integrity::Estimated,
    )
}

// All field accesses here can fail on short headers. In particular don't signal
// a partial recovery just because a weak two-byte magic was found at EOF.
fn classify<'a>(key: &'a str, b: &[u8]) -> Option<(&'a str, u64)> {
    let byte = |i: usize| b.get(i).copied();
    let le16 = |i: usize| Some(u16::from_le_bytes(*b.get(i..)?.first_chunk()?));
    let be16 = |i: usize| Some(u16::from_be_bytes(*b.get(i..)?.first_chunk()?));
    let le32 = |i: usize| Some(u32::from_le_bytes(*b.get(i..)?.first_chunk()?));
    let be32 = |i: usize| Some(u32::from_be_bytes(*b.get(i..)?.first_chunk()?));
    let le64 = |i: usize| Some(u64::from_le_bytes(*b.get(i..)?.first_chunk()?));
    let be64 = |i: usize| Some(u64::from_be_bytes(*b.get(i..)?.first_chunk()?));

    let mut ext = key;
    let minimum = match key {
        "3dm" if b.get(24..)?.iter().find(|&&c| c != b' ')?.is_ascii_digit() => 25,
        "ado" if be16(0)? == 1 => 52,
        "afdesign" if b.get(8..12)? == b"nsrP" => le64(32)?.max(40),
        "ahn" if b.starts_with(b"dbf\0") => 18,
        "amd" if b.starts_with(b"Licom-APS Tool File ") => {
            ext = if b.get(21..25)? == b"1.08" {
                "att"
            } else {
                "amt"
            };
            25
        }
        "amd" => {
            if b.get(16..20)? == b"1.19" {
                ext = "atd";
            }
            20
        }
        "ari" if le32(12)? != 0 && le32(20)? != 0 && le32(24)? != 0 => 4096,
        "cdt" => {
            ext = match byte(0)? {
                0xee => "cdl",
                0xef => "cdd",
                _ => "cdt",
            };
            19
        }
        "cow" => {
            let backing = be64(8)?;
            match be32(4)? {
                // QCOW1 stores a two-byte pad before crypt_method.
                1 => backing.max(be64(40)?).max(48),
                2 | 3 => backing.max(be64(40)?).max(be64(48)?).max(be64(64)?).max(72),
                _ => return None,
            }
        }
        "dar" if matches!(byte(14)?, b'N' | b'T') && matches!(byte(15)?, b'N' | b'S') => 16,
        "dbn" if memchr::memmem::find(b, b"[HEADER]").is_some() => 24,
        "ddf" => {
            let beams = le32(16)?;
            let samples = le32(24)?;
            match byte(3)? {
                3 | 4 if matches!(beams, 48 | 96) && samples == 512 => 512,
                5 if matches!(beams, 48 | 64 | 96 | 128) && (512..=4096).contains(&samples) => 512,
                _ => return None,
            }
        }
        "dmp" if byte(11)?.is_ascii_digit() => 12,
        "ds2" | "dss" if b.get(38..62)?.iter().all(u8::is_ascii_digit) => {
            if key == "ds2" {
                512
            } else {
                1024
            }
        }
        "dsstore" if be32(8)? == be32(16)? => (be32(8)? as u64 + be32(12)? as u64).max(20),
        "dump" if b.starts_with(b"PGDMP") && (1..=32).contains(&byte(8)?) => 9,
        "dump" if le32(0)? == 1 && matches!(le32(24)?, 60011 | 60012) => 28,
        "dvr" if b.get(8..12)? == b"XVID" => 16,
        "edb" => 12,
        "exs" if b.get(16..20)? == b"TBOS" => 20,
        "fdb" => 12,
        "fob" => 9,
        "gho" if le64(8)? == 0x101 => 16,
        "gpx" if b.get(8..16)? == b"\x68\x48\x68\xcd\x4c\0\x01\x80" => 16,
        "hds" if le32(20)? != 0 && le32(24)? != 0 && le32(28)? != 0 && le32(36)? != 0 => 40,
        "ibd" => {
            let flags = be32(38 + 16)?;
            match be16(24)? {
                0 if flags != 0 => 0xc078,
                8 if flags == 0 || flags == 0x15 || flags & 0x20 != 0 => 0xc078,
                _ => return None,
            }
        }
        // Reserved follows the two-byte MsgOff in PhotoRec's packed header.
        "it" if le32(58)? == 0 => 62,
        "ldf" | "mdf"
            if b.get(8..22)? == [0; 14]
                && le16(22)? == (if key == "ldf" { 2 } else { 1 })
                && le32(24)? == 99 =>
        {
            28
        }
        "luks" => match be16(6)? {
            1 | 2 if byte(8)?.is_ascii_alphabetic() => 512,
            // LUKS2 uses a binary header size in place of LUKS1's cipher name.
            2 if byte(72)?.is_ascii_alphabetic()
                && (16384..=4194304).contains(&be64(8)?)
                && be64(8)?.is_power_of_two() =>
            {
                be64(8)?
            }
            _ => return None,
        },
        "mat" if matches!(b.get(124..128)?, b"\0\x01IM" | b"\x01\0MI") => 128,
        "maxis" if b.get(5..8)? == [0; 3] => 96,
        "mcd" if le16(0)? == 0 => 25,
        "mk5" if b.get(28..32)? == b"\0\x40\x1c\x46" => 32,
        "myi" if b.starts_with(b"\xfe\xfe\x07\x01") => 4,
        "myi"
            if b.starts_with(b"\xfe\x01")
                && (7..=10).contains(&byte(2)?)
                && byte(3)? == 9
                && byte(5)? == 0 =>
        {
            ext = "frm";
            6
        }
        "nd2" if byte(51)?.is_ascii_digit() => 52,
        "nds" if b.get(12..16)? != b"NTRJ" => 0x180,
        "nsf" if be16(16)? == 0x2585 => 18,
        "prd" if b.get(13..16)? == b"\xdb\xe4@" && b.get(21..24)? == b"\xdb\xe4@" => 24,
        "ptb" if (1..=4).contains(&le16(4)?) => 6,
        "pzh" => 2510,
        "qdf" => 6,
        "reg" if b.starts_with(b"regf") && le32(28)? <= 1 => 4096,
        "reg" if b.starts_with(b"CREG") && b.len() >= 12 => 4096,
        "rvl" if matches!(le16(4)?, 1 | 2) && b.get(9..12)? == [0; 3] => 28,
        "steuer2014" if le32(8)? == le32(12)? => {
            ext = match le32(8)? {
                0..=18 => "steuer2014",
                19 => "steuer2015",
                20 => "steuer2016",
                21 => "steuer2017",
                22 => "steuer2018",
                23 => "steuer2019",
                _ => "steuer2020",
            };
            16
        }
        "v2i" if le32(20)? == 0x80413 => 24,
        "vmdk" if b.starts_with(b"COWD") && (1..=0x200000).contains(&le32(16)?) => 512,
        "vmdk"
            if b.starts_with(b"KDMV")
                && (1..=0x200000).contains(&le64(20)?)
                && (1..=512).contains(&le32(44)?)
                && le64(64)? <= 1 << 32 =>
        {
            512 * le64(64)?.max(1)
        }
        "wld" => {
            ext = match byte(11)? {
                1 => "map",
                2 => "wld",
                3 => "plr",
                _ => return None,
            };
            12
        }
        "x3f" if le32(28)? != 0 && le32(32)? != 0 && matches!(le32(36)?, 0 | 90 | 180 | 270) => {
            1024
        }
        "xcf" if byte(13)? == 0 && be32(14)? != 0 && be32(18)? != 0 && be32(22)? <= 2 => 26,
        "xv" if b.get(7..10)?.iter().all(|x| (32..=126).contains(x)) => 10,
        "z2d"
            if be16(40)? == 0xc340
                && be16(48)? == 0xc340
                && be16(56)? == 0xbf40
                && be16(64)? == 0xbf40
                && be16(72)? == 0xb740 =>
        {
            74
        }
        "zpr" if b.get(76..79)? == b"RPZ" => 79,
        _ => return None,
    };
    Some((ext, minimum))
}

fn xfs(v: &View<'_>) -> Probe {
    if v.len() < 30 {
        return Ok(None);
    }
    let h = read::<30>(v, 0)?;
    if &h[..4] == b"XFSB" {
        let [block, sector, inode] = read::<3>(v, 120)?;
        if !(9..16).contains(&block)
            || !(9..=block).contains(&sector)
            || !(8..=block).contains(&inode)
            || u32::from_be_bytes(h[4..8].try_into().unwrap()) != 1 << block
            || u16::from_be_bytes(read(v, 102)?) != 1 << sector
            || u16::from_be_bytes(read(v, 104)?) != 1 << inode
        {
            return Ok(None);
        }
        return extent(v, "xfs", 1 << block, Integrity::Structural);
    }
    // Non-superblock metadata has no self-describing block size. Stop
    // immediately after one scanner sector as in data_check_stopasap.
    let valid = if h.starts_with(b"IN") {
        h[4] == 2 && h[22..30] == [0; 8]
    } else {
        matches!(&h[..4], b"XAGF" | b"XAGI" | b"ABTB" | b"ABTC" | b"IABT")
            && h[4..8] == 1u32.to_be_bytes()
    };
    if !valid {
        return Ok(None);
    }
    extent(v, "xfs", 512, Integrity::Estimated)
}

fn yamaha(v: &View<'_>) -> Probe {
    let h = read::<512>(v, 0)?;
    if &h[16..24] != b"Ver 01.0" || &h[48..52] != b"YSFC" {
        return Ok(None);
    }
    let extension = match &h[6..14] {
        s if s.starts_with(b"SONG") => "x4s",
        s if s.starts_with(b"PATTERN") => "x4p",
        b"ARPEGGIO" => "x4g",
        _ => "x4a",
    };
    // The catalog is not necessarily sorted. Each record's second word
    // points to another record, whose second word is the section length.
    let last = h[128..]
        .as_chunks::<8>()
        .0
        .iter()
        .map(|entry| u32::from_be_bytes(entry[4..].try_into().unwrap()) as u64)
        .max()
        .unwrap();
    if last < 512 {
        return Ok(None);
    }
    let length = u32::from_be_bytes(read(v, last + 4)?) as u64;
    if length < 8 {
        return Ok(None);
    }
    extent(v, extension, last + length, Integrity::Structural)
}

fn xm(v: &View<'_>) -> Probe {
    let [p0, p1, i0, i1] = read::<4>(v, 70)?;
    let patterns = u16::from_le_bytes([p0, p1]);
    let instruments = u16::from_le_bytes([i0, i1]);
    if patterns > 256 || instruments > 256 {
        return Ok(None);
    }
    let mut pos = 336;
    for _ in 0..patterns {
        let p = read::<9>(v, pos)?;
        if p[..4] != 9u32.to_le_bytes() {
            return Ok(None);
        }
        pos += 9 + u16::from_le_bytes([p[7], p[8]]) as u64;
    }
    for _ in 0..instruments {
        let size = u32::from_le_bytes(read(v, pos)?) as u64;
        if size < 29 {
            return Ok(None);
        }
        let count = u16::from_le_bytes(read(v, pos + 27)?) as usize;
        pos += size;
        if count != 0 {
            if size != 263 || count > 256 {
                return Ok(None);
            }
            // All sample headers precede the PCM for this instrument.
            let mut samples = vec![0; count * 40];
            v.read_at(pos, &mut samples)?;
            pos += samples.len() as u64;
            for sample in samples.as_chunks::<40>().0 {
                pos += u32::from_le_bytes(sample[..4].try_into().unwrap()) as u64;
            }
        }
    }
    if pos < 365 {
        return Ok(None);
    }
    extent(v, "xm", pos, Integrity::Structural)
}

// JPEG XR's TIFF-like container uses separate color and alpha planes. Include
// referenced metadata in the extent even when it follows the compressed data.
fn wdp(v: &View<'_>) -> Probe {
    let word = |b: &[u8]| u16::from_le_bytes(b[..2].try_into().unwrap());
    let long = |b: &[u8]| u32::from_le_bytes(b[..4].try_into().unwrap()) as u64;
    let mut pending = vec![long(&read::<4>(v, 4)?)];
    let mut visited = std::collections::BTreeSet::new();
    let mut end = 8;
    let mut image = false;
    while let Some(p) = pending.pop() {
        if p < 8 || visited.len() >= 64 || !visited.insert(p) {
            return Ok(None);
        }
        let n = word(&read::<2>(v, p)?) as usize;
        if !(1..=4096).contains(&n) {
            return Ok(None);
        }
        let mut table = vec![0; n * 12 + 4];
        v.read_at(p + 2, &mut table)?;
        end = end.max(p + 2 + table.len() as u64);
        let next = long(&table[n * 12..]);
        if next != 0 {
            pending.push(next);
        }
        // Offset/count pairs for the image, alpha, thumbnail, strips and tiles.
        let mut ranges: [Vec<u64>; 10] = std::array::from_fn(|_| vec![]);
        for entry in table.as_chunks::<12>().0 {
            let tag = word(entry);
            let kind = word(&entry[2..]);
            let count = long(&entry[4..]);
            let unit = match kind {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 | 13 => 4,
                5 | 10 | 12 => 8,
                _ => return Ok(None),
            };
            let bytes = count * unit;
            let address = long(&entry[8..]);
            if bytes > 4 {
                if address < 8 {
                    return Ok(None);
                }
                end = end.max(address + bytes);
            }
            let slot = match tag {
                0xbcc0..=0xbcc3 => Some((tag - 0xbcc0) as usize),
                513 => Some(4),
                514 => Some(5),
                273 => Some(6),
                279 => Some(7),
                324 => Some(8),
                325 => Some(9),
                330 | 33424 | 34665 | 34853 | 40965 => None,
                _ => continue,
            };
            if !matches!(kind, 3 | 4 | 13) || !(1..=65536).contains(&count) {
                return Ok(None);
            }
            let target = if let Some(i) = slot {
                if !ranges[i].is_empty() {
                    return Ok(None);
                }
                &mut ranges[i]
            } else {
                if pending.len() + count as usize > 64 {
                    return Ok(None);
                }
                &mut pending
            };
            let mut external;
            let data = if bytes > 4 {
                external = vec![0; bytes as usize];
                v.read_at(address, &mut external)?;
                &external[..]
            } else {
                &entry[8..8 + bytes as usize]
            };
            for item in data.chunks_exact(unit as usize) {
                target.push(if unit == 2 {
                    word(item) as u64
                } else {
                    long(item)
                });
            }
        }
        for pair in ranges.as_chunks::<2>().0 {
            if pair[0].len() != pair[1].len() {
                return Ok(None);
            }
            for (&offset, &length) in pair[0].iter().zip(&pair[1]) {
                if offset < 8 || length == 0 {
                    return Ok(None);
                }
                end = end.max(offset + length);
            }
        }
        image |= !ranges[0].is_empty();
    }
    if !image {
        return Ok(None);
    }
    extent(v, "wdp", end, Integrity::Structural)
}
