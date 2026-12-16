//! Additional structural carvers. All addresses are relative to the signature.
//! EOF permits explicit partial recovery. Contradictory fields reject the hit.
use crate::{Extent, Integrity, Signature, View};
use std::io;

type Probe = io::Result<Option<Extent>>;

macro_rules! require {
    ($test:expr) => {
        if !$test {
            return Ok(None);
        }
    };
}

mod audio;
mod document;
mod flac;
mod images;
mod ole;
pub(crate) use ole::summary_information;
mod video;

const RULES: &[(&str, &str, &[&[u8]])] = &[
    (
        "mp3",
        "MPEG Layer III audio",
        &[
            b"ID3",
            b"\xff\xfa",
            b"\xff\xfb",
            b"\xff\xf2",
            b"\xff\xf3",
            b"\xff\xe2",
            b"\xff\xe3",
        ],
    ),
    (
        "aac",
        "AAC audio in ADTS frames",
        &[b"\xff\xf0", b"\xff\xf1", b"\xff\xf8", b"\xff\xf9"],
    ),
    ("flac", "Free Lossless Audio Codec", &[b"fLaC"]),
    ("amr", "AMR and AMR-WB speech", &[b"#!AMR\n", b"#!AMR-WB\n"]),
    ("caf", "Apple Core Audio Format", &[b"caff\0\x01\0\0"]),
    ("ape", "Monkey's Audio", &[b"MAC "]),
    ("wv", "WavPack audio", &[b"wvpk"]),
    (
        "asf",
        "Advanced Systems Format (WMV, WMA)",
        &[b"\x30\x26\xb2\x75\x8e\x66\xcf\x11\xa6\xd9\x00\xaa\x00\x62\xce\x6c"],
    ),
    ("mkv", "Matroska and WebM", &[b"\x1a\x45\xdf\xa3"]),
    (
        "mpg",
        "MPEG program and video streams",
        &[b"\0\0\x01\xba", b"\0\0\x01\xb3"],
    ),
    ("flv", "Flash Video", &[b"FLV\x01"]),
    ("swf", "Shockwave Flash", &[b"FWS", b"CWS", b"ZWS"]),
    ("rm", "RealMedia", &[b".RMF"]),
    (
        "doc",
        "OLE compound documents (Word, Excel, PowerPoint)",
        &[b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1"],
    ),
    ("djv", "DjVu document", &[b"AT&TFORM"]),
    ("icns", "Apple icon family", &[b"icns"]),
    ("jp2", "JPEG 2000 image", &[b"\0\0\0\x0cjP  \r\n\x87\n"]),
    ("psb", "Photoshop large document", &[b"8BPS\0\x02"]),
    (
        "pnm",
        "Binary Netpbm image",
        &[b"P4\n", b"P5\n", b"P6\n", b"P4 ", b"P5 ", b"P6 "],
    ),
    (
        "pcx",
        "PC Paintbrush image",
        &[b"\x0a\x05\x01", b"\x0a\x03\x01", b"\x0a\x02\x01"],
    ),
    ("dpx", "Digital Picture Exchange", &[b"SDPX", b"XPDS"]),
    ("rtf", "Rich Text Format", &[b"{\\rtf"]),
    (
        "exr",
        "OpenEXR scanline or tiled image",
        &[b"\x76\x2f\x31\x01"],
    ),
    ("ts", "MPEG transport stream", &[b"G\x40\0", b"G\x40\x11"]),
    (
        "m2ts",
        "Timestamped MPEG transport stream",
        &[b"G\x40\0", b"G\x40\x11"],
    ),
    ("raf", "Fujifilm raw image", &[b"FUJIFILMCCD-RAW "]),
];

pub(crate) fn signatures() -> Vec<Signature> {
    RULES
        .iter()
        .flat_map(|&(key, _, magic)| {
            magic.iter().map(move |&m| Signature {
                key: key.into(),
                magic: m.to_vec(),
                offset: if key == "m2ts" { 4 } else { 0 },
                structured: true,
            })
        })
        .collect()
}

pub(crate) fn description(key: &str) -> Option<&'static str> {
    RULES.iter().find(|r| r.0 == key).map(|r| r.1)
}

pub(crate) fn probe(key: &str, v: &View<'_>) -> Probe {
    match key {
        "mp3" | "aac" => audio::frames(v, key),
        "amr" => audio::amr(v),
        "wv" => audio::wavpack(v),
        "caf" => audio::caf(v),
        "ape" => audio::ape(v),
        "flac" => flac::flac(v),
        "asf" => video::asf(v),
        "mkv" => video::matroska(v),
        "mpg" => video::mpeg(v),
        "flv" => video::flv(v),
        "swf" => video::swf(v),
        "rm" => video::real(v),
        "doc" => ole::compound(v),
        "djv" => images::djvu(v),
        "jp2" => images::jp2(v),
        "icns" => images::icns(v),
        "psb" => images::photoshop(v),
        "pnm" => images::netpbm(v),
        "pcx" => images::pcx(v),
        "dpx" => images::dpx(v),
        "rtf" => document::rtf(v),
        "exr" => images::exr(v),
        "ts" | "m2ts" => video::transport(v, key),
        "raf" => images::raf(v),
        _ => Ok(None),
    }
}

fn found(v: &View<'_>, ext: &str, size: u64) -> Probe {
    if size > v.len() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(Some(Extent {
        size,
        extension: ext.into(),
        integrity: Integrity::Structural,
    }))
}

fn read<const N: usize>(v: &View<'_>, p: u64) -> io::Result<[u8; N]> {
    let mut b = [0; N];
    v.read_at(p, &mut b)?;
    Ok(b)
}

fn be16(b: &[u8]) -> u64 {
    u16::from_be_bytes(b[..2].try_into().unwrap()).into()
}
fn le16(b: &[u8]) -> u64 {
    u16::from_le_bytes(b[..2].try_into().unwrap()).into()
}
fn be24(b: &[u8]) -> u64 {
    (u64::from(b[0]) << 16) | be16(&b[1..])
}
fn be32(b: &[u8]) -> u64 {
    u32::from_be_bytes(b[..4].try_into().unwrap()).into()
}
fn le32(b: &[u8]) -> u64 {
    u32::from_le_bytes(b[..4].try_into().unwrap()).into()
}
fn be64(b: &[u8]) -> u64 {
    u64::from_be_bytes(b[..8].try_into().unwrap())
}
fn le64(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[..8].try_into().unwrap())
}
