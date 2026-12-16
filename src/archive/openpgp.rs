//! Binary OpenPGP. Walk packet lengths only, including RFC 4880
//! partial-body runs. Never decrypt, interpret or export key material.
use super::*;

fn pubkey(id: u8) -> bool {
    matches!(id,1..=3|16..=20|22|25..=28)
}

fn mpi_end(v: &View<'_>, start: u64, end: u64) -> Result<u64> {
    require(start + 2 <= end)?;
    let bits = be16(&read::<2>(v, start)?);
    require((1..=16384).contains(&bits))?;
    let next = start + 2 + bits.div_ceil(8);
    require(next <= end)?;
    Ok(next)
}

fn valid_body(v: &View<'_>, tag: u8, pos: u64, n: u64) -> Result<()> {
    let mut b = [0; 16];
    v.read_at(pos, &mut b[..n.min(16) as usize])?;
    require(match tag {
        1 => {
            require(n >= 13 && b[0] == 3 && pubkey(b[9]))?;
            let next = mpi_end(v, pos + 10, pos + n)?;
            if matches!(b[9], 16 | 20) {
                mpi_end(v, next, pos + n)?;
            }
            true
        }
        2 => match b[0] {
            3 => n >= 17 && b[1] == 5 && pubkey(b[15]),
            4..=6 => n >= 6 && pubkey(b[2]),
            _ => false,
        },
        3 => {
            let min = match b[2] {
                0 => 4,
                1 => 12,
                3 => 13,
                _ => return Err(Failure::Reject),
            };
            n >= min && b[0] == 4 && matches!(b[1],1..=4|7..=13)
        }
        4 => n >= 13 && b[0] == 3 && pubkey(b[3]),
        5 | 6 | 7 | 14 => match b[0] {
            2 | 3 => n >= 8 && pubkey(b[7]),
            4..=6 => n >= 6 && pubkey(b[5]),
            _ => false,
        },
        9 => n > 0,
        10 => n == 3 && &b[..3] == b"PGP",
        18 => n > 1 && matches!(b[0], 1 | 2),
        8 | 11..=13 | 17 | 19 | 61 => n != 0,
        _ => false,
    })
}

// Returns the first payload byte, length, and partial-body flag.
fn chunk(v: &View<'_>, p: u64, old: Option<u8>) -> Result<(u64, u64, bool)> {
    require(p < v.len())?;
    if let Some(typ) = old {
        let len = 1u64 << typ;
        require(p + len <= v.len())?;
        let n = match typ {
            0 => read::<1>(v, p)?[0] as u64,
            1 => be16(&read::<2>(v, p)?),
            _ => be32(&read::<4>(v, p)?),
        };
        return Ok((p + len, n, false));
    }
    let b = read::<1>(v, p)?[0];
    match b {
        0..=191 => Ok((p + 1, b as u64, false)),
        192..=223 if p + 2 <= v.len() => Ok((
            p + 2,
            192 + ((b as u64 - 192) << 8) + read::<1>(v, p + 1)?[0] as u64,
            false,
        )),
        224..=254 => Ok((p + 1, 1 << (b & 31), true)),
        255 if p + 5 <= v.len() => Ok((p + 5, be32(&read::<4>(v, p + 1)?), false)),
        _ => Err(Failure::Reject),
    }
}

pub(super) fn probe(v: &View<'_>) -> Result<Extent> {
    let mut pos = 0;
    let mut count = 0;
    let mut first = [0; 4];
    let mut session = false;
    let mut ext = "gpg";
    let mut partial = false;
    let mut tag = 0;
    for _ in 0..65536 {
        if pos >= v.len() {
            break;
        }
        let mut old = None;
        if !partial {
            let c = read::<1>(v, pos)?[0];
            if c & 128 == 0 {
                break;
            }
            tag = if c & 64 != 0 { c & 63 } else { (c >> 2) & 15 };
            if tag == 10 && count != 0 {
                break;
            }
            if tag == 10 {
                ext = "pgp";
            }
            if matches!(tag, 9 | 18) {
                require(session)?;
            }
            if matches!(tag, 1 | 3) {
                session = true;
            }
            pos += 1;
            if c & 64 == 0 {
                let typ = c & 3;
                if typ == 3 {
                    require(session && tag == 9 && pos < v.len())?;
                    return estimate(ext, v, pos + 1);
                }
                old = Some(typ);
            }
        }
        let (start, len, more) = chunk(v, pos, old)?;
        // Weak signatures can match arbitrary sectors. Never offer partial
        // recovery based on an unvalidated first packet.
        if !partial {
            require(
                start + len <= v.len()
                    || (session && matches!(tag, 9 | 18) && start + 16 <= v.len()),
            )?;
            valid_body(v, tag, start, len)?;
            if count < 4 {
                first[count] = tag;
            }
        }
        pos = start + len;
        within(v, pos)?;
        if !more {
            count += 1;
            if session && matches!(tag, 9 | 18) {
                return structural(ext, v, pos);
            }
        } else {
            require(partial || matches!(tag, 8 | 9 | 11 | 18))?;
        }
        partial = more;
    }
    require(!partial && (2..65536).contains(&count))?;
    require(
        ext == "pgp"
            || matches!(
                first,
                [6, 13, 2, 12 | 14] | [5, 13, 2, 12] | [5, 61, 61, 61]
            ),
    )?;
    structural(ext, v, pos)
}
