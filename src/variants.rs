//! Additional PhotoRec registrations for families with existing Rust probes.
//! Dispatch by the matched signature, preserving each family's CLI filter.
use crate::{Extent, Integrity, Signature, View};
use std::io;

type Probe = io::Result<Option<Extent>>;

macro_rules! require {
    ($condition:expr) => {
        if !$condition {
            return Ok(None);
        }
    };
}

mod images;
#[cfg(test)]
mod tests;
mod video;

// file_qbb.c also checks V\0\0\0 at offset 4. The translated handler
// already matches its mandatory MAUI at 96 and checks both fields.
#[rustfmt::skip]
const RULES: &[(&str, usize, &[u8])] = &[
    ("dat", 0, b"0~\0\0\0\0\0\0"),
    ("dat", 4, b"NFPKDDAT"),
    ("dat", 10, b"NFPKDDAT"),
    ("drw", 0, b"\x01\xff\x02\x04\x03\x02\0\x02\x02\x02"),
    ("mb", 8, b"MPLEFOR4"),
    ("pst", 0, b"\x9c\xcb\xcb\x8d\x13\x75\xd2\x11\x91\x58\x00\xc0\x4f\x79\x56\xa4"),
    ("qbb", 20, b"\x5e\xba\x7a\xda"),
    ("ogg", 0, b"OggS\0\x06"),
    ("pcx", 0, b"\x0a"),
    ("mp4", 4, b"cmov"),
    ("mp4", 4, b"cmvd"),
    ("mp4", 4, b"dcom"),
    ("mp4", 4, b"free"),
    ("mp4", 4, b"jp2h"),
    ("mp4", 4, b"mdat"),
    ("mp4", 4, b"mdia"),
    ("mp4", 4, b"moov"),
    ("mp4", 4, b"PICT"),
    ("mp4", 4, b"pnot"),
    ("mp4", 4, b"skip"),
    ("mp4", 4, b"stbl"),
    ("mp4", 4, b"trak"),
    ("mp4", 4, b"wide"),
    ("mp4", 4, b"jP  "),
    ("png", 0, b"\x8bJNG\r\n\x1a\n"),
    ("png", 0, b"\x8aMNG\r\n\x1a\n"),
    ("pnm", 0, b"P1\n# "),
    ("pnm", 0, b"P2\n# "),
    ("pnm", 0, b"P3\n# "),
    ("riff", 0, b"RIFX"),
    ("zip", 0, b"PK00PK\x03\x04"),
    ("mpg", 0, b"\0\0\x01\xb5"),
    ("mpg", 0, b"\0\0\x01\xbb"),
    ("m2ts", 215, b"HDMV"),
    ("m2ts", 215, b"HDPR"),
    ("m2ts", 215, b"SDVS"),
    ("m2ts", 395, b"TSHV"),
    ("ts", 0, b"G"),
    ("ts", 4, b"G"),
];

pub(crate) fn signatures() -> Vec<Signature> {
    RULES
        .iter()
        .map(|&(key, offset, magic)| Signature {
            key: key.into(),
            offset,
            magic: magic.into(),
            structured: true,
        })
        .collect()
}

pub(crate) fn handles(sig: &Signature) -> bool {
    sig.structured && RULES.contains(&(sig.key.as_str(), sig.offset, sig.magic.as_slice()))
}

fn read<const N: usize>(v: &View<'_>, at: u64) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    v.read_at(at, &mut bytes)?;
    Ok(bytes)
}

fn extent(extension: &str, size: u64, integrity: Integrity) -> Probe {
    Ok(Some(Extent {
        extension: extension.into(),
        size,
        integrity,
    }))
}

pub(crate) fn probe(sig: &Signature, v: &View<'_>) -> Probe {
    // Confirm the entire trigger, even for header-only variants.
    let mut magic = [0; 16];
    require!(handles(sig) && (sig.offset + sig.magic.len()) as u64 <= v.len());
    let Some(matched) = magic.get_mut(..sig.magic.len()) else {
        return Ok(None);
    };
    v.read_at(sig.offset as u64, matched)?;
    require!(matched == sig.magic.as_slice());
    let ext = match sig.key.as_str() {
        "dat" => {
            if sig.offset != 0 {
                let at = sig.offset as u64 + 44;
                require!(v.len() >= at + 12 && &read::<12>(v, at)? == b"BrowserVisit");
            }
            return extent("dat", v.len().min(2 << 20), Integrity::Estimated);
        }
        "drw" => "drw",
        "pst" => "wab",
        "mb" => {
            require!(&read::<4>(v, 0)? == b"FOR4");
            "mp"
        }
        "qbb" => {
            require!(v.len() >= 0x880 && &read::<6>(v, 0x87a)? == b"Sybase");
            "qbw"
        }
        "riff" => {
            require!(v.len() >= 12 && &read::<4>(v, 8)? == b"Egg!");
            let size = u64::from(u32::from_be_bytes(read(v, 4)?)) + 8;
            require!(size >= 12);
            if size > v.len() {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            return extent("aep", size, Integrity::Structural);
        }
        "ogg" => return crate::extra::probe("ogg", v),
        "pcx" => return images::pcx(v),
        "zip" => return crate::formats::probe("zip", v),
        "png" => return images::network_graphics(v, sig.magic[1] == b'M'),
        "pnm" => return images::netpbm(v, sig.magic[1]),
        "mp4" => return video::mov(v),
        "mpg" => return video::mpeg(v, sig.magic[3]),
        "ts" | "m2ts" => return video::transport(v, sig),
        _ => return Ok(None),
    };
    extent(ext, v.len().min(16 << 20), Integrity::Estimated)
}
