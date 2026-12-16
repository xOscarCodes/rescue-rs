//! Header-only portions of the corresponding PhotoRec file_*.c callbacks.
//! Inputs with a declared end outside the available file may still have a
//! label. Never use this evidence to publish a length, hash or integrity.
use super::FileLabel;
use crate::{Signature, View};
use std::{io, sync::OnceLock};

#[derive(serde::Deserialize)]
struct Registration<'a> {
    key: &'a str,
    hint: &'a str,
    offset: usize,
    hex: &'a str,
    callback: &'a str,
}

struct Header {
    sig: Signature,
    hint: &'static str,
    callback: &'static str,
}

// Keep the original offsets and exact magic independent of shortened search
// triggers and native-only variants. No file-supplied lengths are allocated.
fn registrations() -> &'static [Header] {
    static HEADERS: OnceLock<Vec<Header>> = OnceLock::new();
    HEADERS.get_or_init(|| {
        let rules: Vec<Registration<'static>> =
            serde_json::from_str(include_str!("../../signatures.json"))
                .expect("checked-in PhotoRec registration inventory");
        let mut headers: Vec<_> = rules
            .into_iter()
            .filter(|r| {
                matches!(
                    r.callback,
                    "1cd"
                        | "abr"
                        | "amr"
                        | "axx"
                        | "bac"
                        | "bin"
                        | "bvr"
                        | "chm"
                        | "qcow1"
                        | "qcow2"
                        | "d2s"
                        | "dad"
                        | "datIE"
                        | "evt"
                        | "fh5"
                        | "fit"
                        | "hdf"
                        | "ifo"
                        | "iso"
                        | "itunes"
                        | "jks"
                        | "jsonlz4"
                        | "mdp"
                        | "myo"
                        | "nk2"
                        | "one"
                        | "pf"
                        | "psf"
                        | "pst"
                        | "dbx"
                        | "raf"
                        | "rar15fmt"
                        | "rar50fmt"
                        | "rm"
                        | "rw2"
                        | "studio"
                        | "fasttxt"
                        | "thunderbird"
                        | "mbox"
                        | "xmp"
                        | "veg"
                        | "wad"
                        | "wdp"
                        | "wtv"
                        | "xpt"
                )
            })
            .map(|r| Header {
                sig: Signature {
                    key: r.key.into(),
                    offset: r.offset,
                    structured: true,
                    magic: (0..r.hex.len())
                        .step_by(2)
                        .map(|n| u8::from_str_radix(&r.hex[n..n + 2], 16).unwrap())
                        .collect(),
                },
                hint: r.hint,
                callback: r.callback,
            })
            .collect();
        headers.sort_by_key(|r| (r.sig.offset, std::cmp::Reverse(r.sig.magic.len())));
        headers
    })
}

fn abr(b: &[u8; 512]) -> bool {
    let mut pos = 4;
    while pos < 500 {
        if &b[pos..pos + 4] != b"8BIM" {
            return false;
        }
        let length = u32::from_be_bytes(b[pos + 8..pos + 12].try_into().unwrap()) as usize;
        pos = (pos + 12).saturating_add(length);
    }
    true
}

fn header_ok(callback: &str, b: &[u8; 512], magic: &[u8]) -> bool {
    let le = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let be = |i: usize| u32::from_be_bytes(b[i..i + 4].try_into().unwrap());
    match callback {
        "1cd" => le(12) != 0,
        "abr" => abr(b),
        "amr" => b[6] & 0x83 == 0 && le(6) != 0,
        "axx" => le(37) >= 5,
        "bac" => be(4) >= 24,
        "bin" => le(2) >= 65,
        "chm" => le(104) >= 108,
        "d2s" => le(8) >= 20,
        "dad" => le(12) >= 16,
        "datIE" => le(28) >= 32,
        "evt" => le(48) >= 8,
        "fh5" => be(8) >= 12,
        "fit" => b[0] >= 12,
        "hdf" => b[4..6] != [0; 2],
        "iso" => {
            let blocks = le(80);
            let unit = u16::from_le_bytes([b[128], b[129]]);
            blocks != be(84)
                || b[130..132] != unit.to_be_bytes()
                || u64::from(blocks) * u64::from(unit) >= 32768 + 512
        }
        "itunes" => le(8) >= 104,
        "jks" | "jsonlz4" => le(8) != 0,
        "myo" => le(0) >= 2515,
        "one" => le(196) >= 200,
        "pf" => le(12) >= 84,
        "pst" if matches!(b[10], 14 | 15) => le(168) >= 461,
        "pst" => u64::from_le_bytes(b[184..192].try_into().unwrap()) >= 513,
        "dbx" => le(124) >= 128,
        "raf" => {
            [84, 92, 100].iter().any(|&i| be(i + 4) != 0)
                && [84, 92, 100]
                    .iter()
                    .all(|&i| be(i + 4) == 0 || be(i) >= 108)
        }
        "rm" => be(14) >= 3,
        "rw2" | "wdp" => le(4) >= 8,
        "fasttxt" => b[magic.len()] != 0,
        "thunderbird" | "mbox" => {
            !b[..64].contains(&0)
                && (callback == "thunderbird"
                    || !b.starts_with(b"From ")
                    || b.starts_with(b"From MAILER-DAEMON ")
                    || b[5..200].iter().find(|&&c| matches!(c, b'@' | b' ')) == Some(&b'@'))
        }
        "xmp" => b[35] != 0,
        "veg" => le(16) >= 20,
        "wad" => le(4) != 0 && le(8) >= 12,
        "wtv" => le(92) != 0,
        "xpt" => be(20) >= 65,
        "bvr" | "qcow1" | "qcow2" | "ifo" | "mdp" | "nk2" | "psf" | "rar15fmt" | "rar50fmt"
        | "studio" => true,
        _ => false,
    }
}

pub(super) fn refine(
    v: &View<'_>,
    hints: &[String],
    checked: bool,
    file_size: u64,
    label: Option<FileLabel>,
) -> io::Result<Option<FileLabel>> {
    if let Some(mut hit) = label {
        if hit.family == "fasttxt" {
            // Only fidentify uses dotted upstream labels. Output filenames
            // retain their separate safe suffix grammar.
            hit.extension = match hit.extension.as_str() {
                "js" => "sessionstore.js".into(),
                "ini" => "Desktop.ini".into(),
                "cue" if checked && v.len() >= 10 => {
                    let mut head = [0; 10];
                    v.read_at(0, &mut head)?;
                    if head.iter().any(|c| {
                        matches!(c, 0..=7 | 11 | 12 | 16..=31 | 127 | 0xc0 | 0xc1 | 0xf7 | 0xfd..=0xff)
                    }) {
                        return Ok(None);
                    }
                    hit.extension
                }
                _ => hit.extension,
            }
        }
        return Ok(Some(hit));
    }
    let mut head = [0; 512];
    let n = v.len().min(512) as usize;
    v.read_at(0, &mut head[..n])?;
    for h in registrations() {
        let sig = &h.sig;
        if !hints.is_empty() && !hints.iter().any(|k| k == h.hint) {
            continue;
        }
        let end = sig.offset + sig.magic.len();
        if end as u64 > v.len() {
            continue;
        }
        let mut far = [0; 512];
        let b = if sig.offset >= head.len() {
            let count = (v.len() - sig.offset as u64).min(512) as usize;
            v.read_at(sig.offset as u64, &mut far[..count])?;
            if !far.starts_with(&sig.magic) {
                continue;
            }
            if h.callback == "iso" { &far } else { &head }
        } else {
            if head.get(sig.offset..end) != Some(sig.magic.as_slice()) {
                continue;
            }
            &head
        };
        if !header_ok(h.callback, b, &sig.magic) {
            continue;
        }
        let extension = match h.callback {
            "bin" => "Ticket.bin",
            "dbx" => "dbx",
            "thunderbird" | "mbox" => "mbox",
            "fasttxt" => {
                let Some(name) = crate::textvol::upstream_text_extension(&sig.magic) else {
                    continue;
                };
                name
            }
            "xmp" => "xmp",
            _ => &sig.key,
        };
        let accepted = !checked
            || match h.callback {
                // fidentify checks minimum sizes only if a data or file check
                // was installed. It resets calculated_file_size to the real
                // size before file-only checks (notably RAF and FreeHand).
                "qcow1" | "qcow2" | "jks" | "rm" | "raf" | "wad" => true,
                "fh5" => v.len() >= 4096,
                "rar15fmt" | "rar50fmt" => b[10] & 128 != 0,
                "amr" | "evt" | "iso" | "jsonlz4" | "mbox" | "thunderbird" | "xmp" => {
                    crate::compat::probe(sig, v)?.is_some()
                }
                _ => false,
            };
        return Ok(accepted.then(|| FileLabel::header(&sig.key, extension, file_size)));
    }
    Ok(None)
}
