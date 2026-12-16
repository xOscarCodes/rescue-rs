//! Registration-driven readers for file families where PhotoRec accepts a
//! header without computing a file end. Keep their output explicitly estimated
//! and stop at the next accepted file, the family ceiling or end of the range.
use crate::{Extent, Integrity, Signature, View};
use std::io;

fn byte(v: &View<'_>, at: u64) -> io::Result<u8> {
    let mut b = [0];
    v.read_at(at, &mut b)?;
    Ok(b[0])
}

pub(crate) fn probe(sig: &Signature, v: &View<'_>) -> io::Result<Option<Extent>> {
    let key = sig.key.as_str();
    let min = match key {
        "all" => 122,
        "db" if sig.offset == 12 => 20,
        "dvi" if v.len() >= 21 => 21 + u64::from(byte(v, 20)?),
        "dvi" => return Ok(None),
        "fh10" | "sdsk" => 4096,
        "fos" | "imb" => 16,
        "kdb" | "kdbx" => 124,
        "pcb" => 8,
        "qxd" if sig.offset == 2 => 8,
        "x3i" => 1024,
        _ => 0,
    };
    if v.len() < min {
        return Ok(None);
    }
    let ext = match key {
        "qxd" if sig.offset == 2 => "qxp",
        "wks" if sig.magic.starts_with(&[0, 0, 26, 0]) => "wk4",
        "gm" => match sig.magic[4] {
            0x2a => "gm81",
            0x20 | 0xbe | 0xbd | 0x6c => "gmk",
            0x58 => "gm6",
            _ => "gmd",
        },
        "ptf" if v.len() >= 19 => match byte(v, 18)? {
            1 => "ptf",
            5 => "ptx",
            _ => return Ok(None),
        },
        "ptf" => return Ok(None),
        other => other,
    };
    let cap = match key {
        "pap" => 1,
        "cam" | "wallet" => 10,
        _ => 16,
    };
    Ok(Some(Extent {
        size: v.len().min(cap << 20),
        extension: ext.into(),
        integrity: Integrity::Estimated,
    }))
}
