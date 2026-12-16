//! Refine plausible extended-catalog headers using on-disk length evidence.
//! Keep the original estimate for unsupported layouts or a truncated candidate.
use crate::{Extent, Integrity, Signature, View};
use std::io;

mod archive;
mod bytecode;
mod cache;
mod database;
mod disc;
mod documents;
mod dump;
mod games;
mod images;
mod resources;
mod saves;
mod volumes;

// Supplement PhotoRec's fourteen cache magics. A four-byte match for one
// of these extra triggers is only reported after parsing the code object.
const PYC: [u16; 12] = [
    50428, 3350, 3351, 3379, 3394, 3413, 3425, 3439, 3495, 3531, 3571, 3627,
];

pub(super) fn extra() -> impl Iterator<Item = Signature> {
    PYC.into_iter()
        .map(|magic| {
            let [a, b] = magic.to_le_bytes();
            Signature {
                key: "pyc".into(),
                offset: 0,
                magic: vec![a, b, 13, 10],
                structured: true,
            }
        })
        .chain(std::iter::once(Signature {
            key: "wld".into(),
            offset: 1,
            magic: b"\x01\0\0relogic\x02".to_vec(),
            structured: true,
        }))
}

pub(super) fn supplemental(s: &Signature) -> bool {
    (s.key == "wld" && s.magic == b"\x01\0\0relogic\x02")
        || s.key == "pyc"
            && matches!(s.magic.as_slice(), &[a,b,13,10] if PYC.contains(&u16::from_le_bytes([a,b])))
}

pub(super) fn measure(
    s: &Signature,
    v: &View<'_>,
    fallback: Option<Extent>,
) -> io::Result<Option<Extent>> {
    let key = s.key.as_str();
    let result = match key {
        "dump" => dump::boundary(key, v),
        "mdf" | "ldf" => database::boundary(key, v),
        "res" => resources::boundary(key, v),
        "maxis" | "gpx" => games::boundary(key, v),
        "ess" | "wld" => saves::boundary(key, v),
        "bdm" | "cpi" | "mpl" => disc::boundary(key, v),
        "nds" => cache::nds(v),
        "http" => cache::http(v),
        "apple" | "binvox" | "cp" | "it" | "kdbx" | "mat" | "plist" | "xar" => {
            archive::boundary(key, v)
        }
        "reg" | "ibd" | "myi" | "sparseimage" | "vmdk" | "hds" | "cow" | "xfs" => {
            volumes::boundary(key, v)
        }
        "3dm" | "acb" | "asl" | "csh" | "db" | "dcm" | "dsstore" | "dta" | "dvi" | "sav" | "tz"
        | "wks" => documents::boundary(key, v),
        "rdc" | "qkt" | "xv" | "xcf" | "x3f" | "nd2" | "pct" | "orf" | "rw2" | "r3d" => {
            images::boundary(key, v)
        }
        "pyc" | "prc" | "exe" => bytecode::boundary(key, v),
        _ => return Ok(fallback),
    };
    match result {
        Ok(Some(size)) if size >= (s.offset + s.magic.len()) as u64 && size <= v.len() => {
            Ok(Some(Extent {
                size,
                extension: fallback.map_or_else(|| s.key.clone(), |e| e.extension),
                integrity: Integrity::Structural,
            }))
        }
        Ok(_) => Ok(fallback),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(fallback),
        Err(e) => Err(e),
    }
}
