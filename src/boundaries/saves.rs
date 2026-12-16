//! Game save lengths with independent checks on the enclosing structure.
use crate::View;
use flate2::{Decompress, FlushDecompress, Status};
use std::io::{self, BufRead, BufReader, Read};

#[cfg(test)]
mod tests;

type End = io::Result<Option<u64>>;

macro_rules! require {
    ($condition:expr) => {
        if !$condition {
            return Ok(None);
        }
    };
}

pub(super) fn boundary(key: &str, v: &View<'_>) -> End {
    match key {
        "wld" => terraria(v),
        "ess" => skyrim(v),
        _ => Ok(None),
    }
}

fn read<const N: usize>(v: &View<'_>, at: u64) -> io::Result<[u8; N]> {
    let mut b = [0; N];
    v.read_at(at, &mut b)?;
    Ok(b)
}

fn word(v: &View<'_>, at: u64) -> io::Result<u64> {
    Ok(u16::from_le_bytes(read(v, at)?).into())
}

fn dword(v: &View<'_>, at: u64) -> io::Result<u64> {
    Ok(u32::from_le_bytes(read(v, at)?).into())
}

// BinaryWriter strings prefix the UTF-8 bytes with a 7-bit encoded
// length. Limit the name and seed to two length bytes and 4096 bytes each.
fn text(v: &View<'_>, pos: &mut u64, limit: u64) -> io::Result<Option<String>> {
    let [first] = read(v, *pos)?;
    *pos += 1;
    let mut len = u64::from(first & 127);
    if first >= 128 {
        let [second] = read(v, *pos)?;
        *pos += 1;
        require!((1..128).contains(&second));
        len += u64::from(second) << 7;
    }
    require!(len <= 4096 && *pos + len <= limit);
    let mut bytes = vec![0; len as usize];
    v.read_at(*pos, &mut bytes)?;
    *pos += len;
    Ok(String::from_utf8(bytes).ok())
}

fn terraria(v: &View<'_>) -> End {
    let version = dword(v, 0)?;
    require!((194..=511).contains(&version) && read::<8>(v, 4)? == *b"relogic\x02");
    // Before the bestiary and creative powers sections, the table has
    // a reserved zero after the pointer to the footer.
    let count = word(v, 24)?;
    let used = match (version, count) {
        (194..=224, 10) if dword(v, 26 + 9 * 4)? == 0 => 9,
        (225..=511, 11) => 11,
        _ => return Ok(None),
    };
    let mask = 26 + count * 4;
    let tiles = word(v, mask)?;
    let header = mask + 2 + tiles.div_ceil(8);
    require!(tiles != 0 && dword(v, 26)? == header);
    let tile_data = dword(v, 30)?;
    require!(tile_data > header);
    let mut footer = tile_data;
    for i in 2..used {
        let next = dword(v, 26 + 4 * i)?;
        require!(footer < next && next <= v.len());
        footer = next;
    }
    let mut pos = header;
    let Some(name) = text(v, &mut pos, tile_data)? else {
        return Ok(None);
    };
    require!(!name.is_empty() && text(v, &mut pos, tile_data)?.is_some());
    // Generator version (u64), GUID, world ID, bounds and tile dimensions.
    require!(pos + 52 <= tile_data);
    let id = dword(v, pos + 24)?;
    let rows = dword(v, pos + 44)?;
    let columns = dword(v, pos + 48)?;
    require!(rows > 0 && columns > 0 && tile_data + columns <= dword(v, 34)?);

    require!(read::<1>(v, footer)? == [1]);
    pos = footer + 1;
    require!(text(v, &mut pos, v.len())?.as_ref() == Some(&name));
    require!(dword(v, pos)? == id);
    Ok(Some(pos + 4))
}

fn skyrim(v: &View<'_>) -> End {
    require!(read::<13>(v, 0)? == *b"TESV_SAVEGAME" && dword(v, 17)? == 12);
    let header_end = 17 + dword(v, 13)?;
    require!(header_end <= v.len());
    // Version and save number, name, level, location, game time, race.
    let mut pos = 25;
    for i in 0..4 {
        pos += 2 + word(v, pos)?;
        if i == 0 {
            pos += 4;
        }
        require!(pos <= header_end);
    }
    // Sex, two experience values and FILETIME precede the RGBA dimensions.
    require!(pos + 28 == header_end);
    let width = dword(v, pos + 18)?;
    let height = dword(v, pos + 22)?;
    let codec = word(v, pos + 26)?;
    require!((1..=16384).contains(&width) && (1..=16384).contains(&height));
    require!(matches!(codec, 1 | 2));
    let sizes = header_end + 4 * width * height;
    let expanded = dword(v, sizes)?;
    let stored = dword(v, sizes + 4)?;
    let start = sizes + 8;
    // At least a form version, plugin size and 100-byte location table.
    require!((105..=128 << 20).contains(&expanded));
    require!((1..=128 << 20).contains(&stored) && start + stored <= v.len());
    let mut input = BufReader::new(v.suffix(start)?.take(stored));
    let valid = match codec {
        1 => zlib(&mut input, stored, expanded)?,
        _ => lz4(&mut input, expanded)?,
    };
    Ok(valid.then_some(start + stored))
}

// Check the zlib trailer and both declared lengths, discarding the output.
fn zlib(input: &mut impl BufRead, stored: u64, expanded: u64) -> io::Result<bool> {
    let mut decoder = Decompress::new(true);
    let mut output = [0; 16384];
    loop {
        let before = (decoder.total_in(), decoder.total_out());
        let Ok(status) = decoder.decompress(input.fill_buf()?, &mut output, FlushDecompress::None)
        else {
            return Ok(false);
        };
        let after = (decoder.total_in(), decoder.total_out());
        input.consume((after.0 - before.0) as usize);
        if status == Status::StreamEnd {
            return Ok(after == (stored, expanded));
        }
        if before == after || after.1 > expanded {
            return Ok(false);
        }
    }
}

fn lz4_length(input: &mut impl Read, nibble: u8) -> io::Result<u64> {
    let mut len = u64::from(nibble);
    if nibble == 15 {
        loop {
            let mut b = [0];
            input.read_exact(&mut b)?;
            len += u64::from(b[0]);
            if b[0] != 255 {
                break;
            }
        }
    }
    Ok(len)
}

// A single raw LZ4 block. Count literals and matches without reconstructing
// the save. The block must end in a literal sequence at the stored length.
fn lz4(input: &mut impl BufRead, mut remaining: u64) -> io::Result<bool> {
    let expanded = remaining;
    loop {
        let mut token = [0];
        input.read_exact(&mut token)?;
        let literals = lz4_length(input, token[0] >> 4)?;
        if literals > remaining {
            return Ok(false);
        }
        remaining -= literals;
        let mut skip = literals;
        while skip > 0 {
            let n = skip.min(input.fill_buf()?.len() as u64);
            if n == 0 {
                return Ok(false);
            }
            input.consume(n as usize);
            skip -= n;
        }
        if remaining == 0 {
            return Ok(literals >= 5 && input.fill_buf()?.is_empty());
        }
        let mut distance = [0; 2];
        input.read_exact(&mut distance)?;
        let distance = u64::from(u16::from_le_bytes(distance));
        if distance == 0 || distance > expanded - remaining || remaining < 12 {
            return Ok(false);
        }
        let matched = 4 + lz4_length(input, token[0] & 15)?;
        if matched >= remaining {
            return Ok(false);
        }
        remaining -= matched;
    }
}
