//! Bounded PhotoRec carvers, generated registrations and audited Rust decoders.
//! See docs/translated.md for the mapping and differences from upstream.
use crate::{Extent, Integrity, Signature, View};
use std::io;

type Size = io::Result<Option<u64>>;
type Tail = (&'static [u8], u64);

struct Rule {
    key: &'static str,
    description: &'static str,
    offset: usize,
    magic: &'static [u8],
    max: u64,
    boundary: Boundary,
}

enum Boundary {
    Fixed(u64),
    // Unsigned field, offset, multiplier, addend, smallest legal result.
    Length(Number, u64, u64, u64, u64),
    Footer(&'static [Tail]),
    Parse(fn(&View<'_>) -> Size),
}

#[derive(Clone, Copy)]
enum Number {
    Byte,
    Le16,
    Be16,
    Le32,
    Be32,
    Le64,
}

macro_rules! require {
    ($test:expr) => {
        if !$test {
            return Ok(None);
        }
    };
}

mod footers;
mod parsers;
mod rules;
#[cfg(test)]
mod tests;
use rules::RULES;

pub(crate) fn signatures() -> Vec<Signature> {
    let mut sigs = Vec::with_capacity(RULES.len());
    for rule in RULES {
        let mut push = |magic| {
            sigs.push(Signature {
                key: rule.key.to_owned(),
                offset: rule.offset,
                magic,
                structured: true,
            })
        };
        if rule.key == "ttf" {
            // The sfnt version alone is extremely common in disk metadata.
            // Upstream fixes the high byte of the count to zero. Incorporate
            // every admissible search tuple to avoid thousands of false hits.
            for count in 1..=255u16 {
                let selector = count.ilog2() as u16;
                let range = 16u16 << selector;
                let mut magic = rule.magic.to_vec();
                magic.push(count as u8);
                for field in [range, selector, count * 16 - range] {
                    magic.extend(field.to_be_bytes());
                }
                push(magic);
            }
        } else {
            push(rule.magic.to_vec());
        }
    }
    sigs
}

pub(crate) fn description(key: &str) -> Option<&'static str> {
    RULES.iter().find(|r| r.key == key).map(|r| r.description)
}

fn read<const N: usize>(v: &View<'_>, pos: u64) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    v.read_at(pos, &mut bytes)?;
    Ok(bytes)
}

macro_rules! number {
    ($name:ident, $type:ty, $endian:ident) => {
        fn $name(data: &[u8]) -> u64 {
            // All callers provide a statically sized field or bounded record.
            <$type>::$endian(data[..size_of::<$type>()].try_into().unwrap()) as u64
        }
    };
}
number!(le16, u16, from_le_bytes);
number!(le32, u32, from_le_bytes);
number!(le64, u64, from_le_bytes);
number!(be16, u16, from_be_bytes);
number!(be32, u32, from_be_bytes);
number!(be64, u64, from_be_bytes);

fn truncated<T>() -> io::Result<T> {
    Err(io::ErrorKind::UnexpectedEof.into())
}

pub(crate) fn probe(key: &str, v: &View<'_>) -> io::Result<Option<Extent>> {
    // The engine may coalesce several registrations for the same family.
    // Re-match before applying a variant's layout or footer.
    for rule in RULES.iter().filter(|r| r.key == key) {
        let min = (rule.offset + rule.magic.len()) as u64;
        if min > v.len() {
            continue;
        }
        let mut header = [0; 256];
        let magic = &mut header[..rule.magic.len()];
        v.read_at(rule.offset as u64, magic)?;
        if rule.magic != magic {
            continue;
        }
        let size = match rule.boundary {
            Boundary::Fixed(n) => Some(n),
            Boundary::Length(kind, pos, scale, extra, minimum) => {
                let field = match kind {
                    Number::Byte => read::<1>(v, pos)?[0] as u64,
                    Number::Le16 => le16(&read::<2>(v, pos)?),
                    Number::Be16 => be16(&read::<2>(v, pos)?),
                    Number::Le32 => le32(&read::<4>(v, pos)?),
                    Number::Be32 => be32(&read::<4>(v, pos)?),
                    Number::Le64 => le64(&read::<8>(v, pos)?),
                };
                let Some(n) = field.checked_mul(scale).and_then(|x| x.checked_add(extra)) else {
                    continue;
                };
                if n < minimum || n > rule.max {
                    continue;
                }
                validate_length(key, v, n)?
            }
            Boundary::Footer(markers) => footers::search(v, rule, markers)?,
            Boundary::Parse(parse) => parse(v)?,
        };
        let Some(size) = size.filter(|s| (min..=rule.max).contains(s)) else {
            continue;
        };
        if size > v.len() {
            return truncated();
        }
        let extension = match key {
            "gp5" if read::<1>(v, 21)?[0] == b'4' => "gp4",
            "lxo" if read::<1>(v, 9)?[0] == b'W' => "lwo",
            "pst" if rule.magic != b"!BDN" => "dbx",
            "qbb" if rule.offset == 96 => "qbw",
            "qbb" if le16(&read::<2>(v, 6)?) == 1 => "qbmb",
            "a" if size >= 18 && &read::<10>(v, 8)? == b"debian-bin" => "deb",
            _ => key,
        };
        return Ok(Some(Extent {
            size,
            extension: extension.to_owned(),
            integrity: Integrity::Structural,
        }));
    }
    Ok(None)
}

// Additional format-specific preconditions for header-derived extents.
fn validate_length(key: &str, v: &View<'_>, n: u64) -> Size {
    match key {
        "3ds" => {
            require!(&read::<2>(v, 0)? == b"MM" && &read::<2>(v, 16)? == b"==");
            require!((6..=n - 16).contains(&le32(&read::<4>(v, 18)?)));
        }
        "aseprite" => {
            let h = read::<28>(v, 0)?;
            let count = le16(&h[6..]);
            require!(count > 0 && n >= 128 + count * 16 && le16(&h[8..]) > 0 && le16(&h[10..]) > 0);
            require!(matches!(le16(&h[12..]), 8 | 16 | 32) && h[20..] == [0; 8]);
            let mut pos = 128;
            for _ in 0..count {
                let frame = read::<6>(v, pos)?;
                let len = le32(&frame);
                require!(len >= 16 && le16(&frame[4..]) == 0xf1fa && pos + len <= n);
                pos += len;
            }
            require!(pos == n);
        }
        "dex" => {
            let h = read::<44>(v, 0)?;
            require!(h[4..7].iter().all(u8::is_ascii_digit) && h[7] == 0);
            require!((112..=n).contains(&le32(&h[36..])) && le32(&h[40..]) == 0x12345678);
        }
        "evtx" => {
            let h = read::<10>(v, 32)?;
            require!(le32(&h) == 128 && le16(&h[4..]) <= 2);
            require!(le16(&h[6..]) == 3 && le16(&h[8..]) == 4096);
        }
        "flp" => require!(&read::<4>(v, 14)? == b"FLdt"),
        "fxp" => {
            require!(&read::<4>(v, 8)? == b"FPCh");
            require!(be32(&read::<4>(v, 56)?) == n - 60);
        }
        "hdr" => {
            let h = read::<18>(v, 0)?;
            require!(le16(&h[6..]) == 256 && le32(&h[8..]) == 0);
            require!(le16(&h[16..]) != 0 || n != 512);
        }
        "icc" => {
            require!(read::<2>(v, 10)? == [0; 2] && read::<28>(v, 100)? == [0; 28]);
            if n > 128 {
                require!(n >= 132 && 132 + 12 * be32(&read::<4>(v, 128)?) <= n);
            }
        }
        "lxo" => require!(matches!(&read::<3>(v, 8)?, b"LXO" | b"LWO")),
        "mb" => require!(&read::<4>(v, 0)? == b"FOR4"),
        "msa" => require!(read::<1>(v, 19)?[0] == 0x40),
        "pf" => require!(matches!(read::<1>(v, 0)?[0], 17 | 23 | 26 | 30 | 31)),
        "pfx" => {
            let h = read::<11>(v, 0)?;
            require!(h[0..2] == [0x30, 0x82] && h[4..9] == [2, 1, 3, 0x30, 0x82]);
            require!((11..=n - 11).contains(&be16(&h[9..])));
        }
        "rx2" => require!(&read::<8>(v, 8)? == b"REX2HEAD"),
        "shp" => {
            require!(read::<20>(v, 4)? == [0; 20] && le32(&read::<4>(v, 28)?) == 1000);
            require!(matches!(
                le32(&read::<4>(v, 32)?),
                0 | 1 | 3 | 5 | 8 | 11 | 13 | 15 | 18 | 21 | 23 | 25 | 28 | 31
            ));
        }
        "stl" => {
            let h = read::<80>(v, 0)?;
            require!(
                h.iter()
                    .position(|b| *b == 0)
                    .is_some_and(|i| i <= 64 && h[i + 1..].iter().all(|&b| b == b' '))
            );
        }
        "woff" => {
            let h = read::<44>(v, 0)?;
            let tables = be16(&h[12..]);
            require!(tables > 0 && 44 + 20 * tables <= n && be16(&h[14..]) == 0);
            for pos in [24, 36] {
                let offset = be32(&h[pos..]);
                let len = be32(&h[pos + 4..]);
                require!((offset == 0 && len == 0) || (offset >= 44 && offset + len <= n));
            }
            for index in 0..tables {
                let t = read::<16>(v, 44 + 20 * index)?;
                let offset = be32(&t[4..]);
                let len = be32(&t[8..]);
                require!(offset >= 44 + 20 * tables && offset + len <= n && len <= be32(&t[12..]));
            }
        }
        "wpd" => {
            let h = read::<12>(v, 0)?;
            require!(h[9..11] == [10, 2] && h[11] != 0 && (24..=n).contains(&le32(&h[4..])));
        }
        _ => {}
    }
    Ok(Some(n))
}
