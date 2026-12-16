//! Header callbacks of the corresponding TestDisk `file_<key>.c` sources
//! including file_drw2.c, file_hdf5.c and file_itu.c
//! (GPL-2.0-or-later, see NOTICE). Unlike the normal translated readers,
//! preserve only checks the C scanner performs before file_check.
use super::{Check, Signature, be16, be32, le16, le32, records, streams};

const MAX: u64 = (1 << 41) - 1;
const AXP_END: &[u8] = b"<\0/\0V\0F\0N\0G\0D\0o\0c\0u\0m\0e\0n\0t\0>\0\r\0\n\0";

pub(super) fn handles(s: &Signature) -> bool {
    match s.key.as_str() {
        "1cd" | "ab" | "als" | "amr" | "ape" | "arj" | "asf" | "asm" | "axp" | "bkf" | "blend"
        | "caf" | "chm" | "d2s" | "dex" | "dpx" | "drw" | "dxf" | "e01" | "evt" | "evtx"
        | "flp" | "fm" | "frm" | "fxp" | "gct" | "gi" | "gp2" | "gp5" | "h5" | "hdr" | "hr9"
        | "icns" | "ifo" | "itu" | "journal" | "key" | "lnk" | "lso" | "lxo" | "mdp" | "mfa"
        | "mfg" | "mrw" | "msa" | "mus" | "njx" | "oci" | "one" | "pa" | "pcx" | "plr" | "prt"
        | "ps" | "psp" | "pst" | "pzf" | "ra" | "raf" | "rm" | "rx2" | "shp" | "stl" | "studio"
        | "tivo" | "tph" | "veg" | "vfb" | "vmg" | "wad" | "wee" | "wim" | "wmf" | "woff"
        | "wpd" | "wtv" | "wv" | "xpt" => s.offset == 0,
        "pf" => s.offset == 1,
        "abr" => s.offset == 2,
        "aseprite" | "cwk" => s.offset == 4,
        "dat" => matches!(s.offset, 0 | 4 | 10),
        "3ds" | "bin" => s.offset == 6,
        "fit" | "mb" => s.offset == 8,
        "pfx" => s.offset == 11,
        "psf" => s.offset == 12,
        "dst" => s.offset == 19,
        "xsv" => s.offset == 20,
        "icc" => s.offset == 36,
        "emf" => s.offset == 40,
        "mobi" => s.offset == 60,
        "vdi" => s.offset == 64,
        "myo" => s.offset == 2510,
        _ => false,
    }
}

// The caller has already matched the entire built-in registration at its
// original offset. Read fields only from the (possibly shortened) header.
pub(super) fn header<'a>(s: &'a Signature, h: &[u8], len: usize) -> Option<(&'a str, Check)> {
    use Check::*;
    let key = s.key.as_str();
    let le = |pos| Some(u64::from(le32(h.get(pos..pos + 4)?)));
    let be = |pos| Some(u64::from(be32(h.get(pos..pos + 4)?)));
    let long = |pos| {
        let n = u64::from_le_bytes(h.get(pos..pos + 8)?.try_into().ok()?);
        (n <= MAX).then_some(n)
    };
    let sized = |n: u64, min| (n >= min).then_some(Size(n));
    let printable = |at| {
        h.get(at..at + 4)
            .is_some_and(|b| b.iter().all(|c| (32..=126).contains(c)))
    };
    let check = match key {
        "1cd" => sized(le(12)? << 12, 4096)?,
        "3ds" if h.starts_with(b"MM") && h.get(16..18)? == b"==" => sized(le(2)?, 19)?,
        "aseprite"
            if h.len() >= 28
                && le16(&h[6..]) != 0
                && le16(&h[8..]) != 0
                && le16(&h[10..]) != 0
                && matches!(le16(&h[12..]), 8 | 16 | 32)
                && h[20..28] == [0; 8] =>
        {
            sized(le(0)?, 128)?
        }
        // The output writer uses a single safe suffix for Ticket.bin.
        "bin" if len >= 65 => sized(le(2)?, 65)?,
        // header_check_chm uses only the low 32 bits at byte 104.
        "chm" => sized(le(104)?, 108)?,
        "d2s" => sized(le(8)?, 20)?,
        "dat" => {
            const CAP: u64 = 2 << 20;
            let n = match s.magic.as_slice() {
                b"Client UrlCache MMF Ver 5.2\0" if le(28)? >= 32 => le(28)?.min(CAP),
                b"0~\0\0\0\0\0\0" => CAP,
                b"NFPKDDAT" if h.get(s.offset + 44..s.offset + 56)? == b"BrowserVisit" => CAP,
                _ => return None,
            };
            Size(n)
        }
        "dex"
            if h.get(4..7)?.iter().all(u8::is_ascii_digit)
                && *h.get(7)? == 0
                && (40..le(32)?).contains(&le(36)?) =>
        {
            Size(le(32)?)
        }
        "dst" if h.starts_with(b"LA:") && h.get(30..34)? == b"\rCO:" => {
            Size(512 + 3 * u64::from(stitches(&h[23..30])?))
        }
        "evtx" if h.get(32..42)? == b"\x80\0\0\0\x01\0\x03\0\0\x10" => {
            Size(4096 + u64::from(le16(h.get(42..44)?)) * 65536)
        }
        "fit" if h.len() >= 12 && h[0] >= 12 => {
            Size(le(4)? + u64::from(h[0]) + if h[0] >= 14 { 2 } else { 0 })
        }
        "flp" if h.get(14..18)? == b"FLdt" => sized(le(18)? + 22, 23)?,
        "fm" => Size(long(9)? + 12833),
        // PhotoRec does not add the initial eight bytes here.
        "fxp" if h.get(8..12)? == b"FPCh" => sized(be(4)?, 60)?,
        "gct" => Size(2416),
        "gi" => Size(long(12)? + 20),
        "h5" if h.len() >= 14 && h[8] <= 2 && h[13] != 0 => {
            if h[13] == 8 {
                let at = if h[8] == 0 { 40 } else { 44 };
                sized(u64::from_le_bytes(h.get(at..at + 8)?.try_into().ok()?), 52)?
            } else {
                UntilNext
            }
        }
        "hdr" if h.get(6..12)? == b"\0\x01\0\0\0\0" => {
            let size = le(20)?;
            if size == 512 && le16(&h[16..]) == 0 {
                return (len >= 512).then_some(("cab", UntilNext));
            }
            // A zero declaration still triggers DC_STOP in the first block.
            Size(size.max(1))
        }
        "icc" if h.get(10..12)? == [0; 2] && h.get(100..128)? == [0; 28] => sized(be(0)?, 128)?,
        "ifo" => Size((be(28)? + 1) * 2048),
        "itu" if len >= 104 => sized(le(8)?, 104)?,
        "journal" if h.get(9..12)? == [0; 3] && (272..=len as u64).contains(&long(88)?) => {
            Size(long(88)? + long(96)?)
        }
        "key" => Size(32),
        "lnk" => Size(link(h)?),
        "lxo" => {
            let ext = match h.get(8..11)? {
                b"LXO" => "lxo",
                b"LWO" => "lwo",
                _ => return None,
            };
            return Some((ext, sized(be(4)? + 8, 11)?));
        }
        "mb" if h.starts_with(b"FOR4") => {
            if s.magic == b"MPLEFOR4" {
                return Some(("mp", UntilNext));
            }
            sized(be(4)? + 8, 16)?
        }
        "mdp" => Size(20 + le(12)? + le(16)?),
        "mrw" if h.len() >= 33 && &h[8..12] == b"\0PRD" => {
            let bits = u64::from(be16(&h[24..])) * u64::from(be16(&h[26..])) * u64::from(h[32]);
            Size(be(4)? + 8 + bits.div_ceil(8))
        }
        "msa" if *h.get(19)? == 0x40 => sized(le(4)?, 20)?,
        "myo" => sized(le(0)? + 1, 2516)?,
        "one" => sized(le(196)?, 200)?,
        "pa" => Size(long(12)? + 70),
        "pf" => sized(le(12)?, 84)?,
        "pfx" if h.starts_with(b"\x30\x82") && h.get(4..9)? == b"\x02\x01\x03\x30\x82" => {
            sized(u64::from(be16(&h[2..])) + 4, 22)?
        }
        "plr" => Size(1856),
        "psf" => Size(be(28)? + 272),
        "pst" => match s.magic.as_slice() {
            b"\xcf\xad\x12\xfe" => return Some(("dbx", sized(le(124)?, 128)?)),
            b"\x9c\xcb\xcb\x8d\x13\x75\xd2\x11\x91\x58\0\xc0\x4f\x79\x56\xa4" => {
                return Some(("wab", UntilNext));
            }
            b"!BDN" if matches!(*h.get(10)?, 14 | 15) => sized(le(168)?, 461)?,
            b"!BDN" => sized(u64::from_le_bytes(h.get(184..192)?.try_into().ok()?), 513)?,
            _ => return None,
        },
        "ra" => match h.get(4..6)? {
            [0, 3] => Size(8 + u64::from(be16(h.get(6..8)?)) + be(18)?),
            [0, 4] if h.get(8..12)? == b".ra4" => {
                Size(40 + u64::from(be16(h.get(18..20)?)) + be(12)?)
            }
            _ => return None,
        },
        "rx2" if h.get(8..16)? == b"REX2HEAD" => sized(be(4)? + 8, 12)?,
        "shp" if len >= 100 && le(28)? == 1000 => sized(be(24)? * 2, 100)?,
        "stl" => {
            let name = h.get(..80)?;
            let end = memchr::memchr(0, name)?;
            if end > 64 || name[end + 1..].iter().any(|&c| c != b' ') {
                return None;
            }
            Size(84 + le(80)? * 50)
        }
        "studio" if len >= 77 => Size(le(14)? + 77),
        "vdi" if le(68)? == 0x10001 && le(344)? >= 512 => {
            let offset = le(344)?;
            if le(76)? == 2 {
                let size = le(384)? * le(376)?;
                if size > MAX - offset {
                    return None;
                }
                Size(offset + size)
            } else if offset <= len as u64 {
                UntilNext
            } else {
                return None;
            }
        }
        "veg" => sized(le(16)?, 20)?,
        "wad" if le(4)? != 0 && (12..=len as u64).contains(&le(8)?) => UntilNext,
        "wim" if h.len() >= 208 && le(8)? >= 208 => {
            let mut end = le(8)?;
            for at in [48, 72, 96, 124] {
                let n =
                    u64::from_le_bytes(h[at..at + 8].try_into().unwrap()) & 0x00ff_ffff_ffff_ffff;
                if n != 0 {
                    end = end.max(long(at + 8)? + n);
                }
            }
            Size(end)
        }
        "wmf" => {
            let at = if h.starts_with(b"\xd7\xcd\xc6\x9a") {
                if le(16)? != 0 {
                    return None;
                }
                22
            } else {
                0
            };
            let size = le(at + 6)? * 2;
            let objects = u64::from(le16(h.get(at + 10..at + 12)?));
            if size < 18 || objects == 0 || 2 * le(at + 12)? + objects > size {
                return None;
            }
            Size(size + at as u64)
        }
        "woff" if h.get(14..16)? == [0; 2] => {
            let n = be(8)?;
            for at in [24, 36] {
                let offset = be(at)?;
                if (1..44).contains(&offset) || offset + be(at + 4)? > n {
                    return None;
                }
            }
            sized(n, 44)?
        }
        "wpd" => {
            let offset = le(4)?;
            match h.get(9..12)? {
                [10, 2, 1..=255] if offset >= 24 => sized(le(20)?, offset)?,
                [10, 2, 0] | [10, 0, _] | [44, 2..=4, _] if (20..=len as u64).contains(&offset) => {
                    UntilNext
                }
                _ => return None,
            }
        }
        "wtv" => sized(le(92)? << 12, 4096)?,
        "xpt" if len >= 65 => sized(be(20)?, 65)?,
        "xsv" => Size(202772),

        // These formats normally use a final footer check. Only AXP, DXF
        // and non-EPS PostScript also have a streaming marker callback.
        "als" if h.get(11..24)? == b"\x0cLiveDocument" => UntilNext,
        "arj"
            if h.len() >= 11
                && (1..=2600).contains(&le16(&h[2..]))
                && h[6] <= h[5]
                && h[5] <= 12
                && h[8] & 1 == 0
                && h[10] == 2 =>
        {
            if h[8] & 0x40 == 0 {
                UntilNext
            } else {
                sized(le(20)?, 35)?
            }
        }
        "asm" if printable(16) => UntilNext,
        "axp" if len >= 112 + AXP_END.len() => Marker(AXP_END),
        "bkf"
            if h.len() >= 52
                && le16(&h[8..]) >= 52
                && h[20..28] == [0; 8]
                && le(36)? == 0
                && h[48] <= 2 =>
        {
            UntilNext
        }
        "cwk" if h.get(12..20)? == [0; 8] && h.get(20..22)? == [0, 1] => UntilNext,
        "drw" if h.starts_with(b"\x01\xff\x02\x04\x03\x02\0\x02\x02\x02") => UntilNext,
        "drw" | "frm" if printable(14) => UntilNext,
        "dxf" => Marker(b"\nEOF"),
        "e01" if h.len() >= 11 => UntilNext,
        "gp5" if *h.get(22)? == b'.' => match h[21] {
            b'4' => return Some(("gp4", UntilNext)),
            b'5' => UntilNext,
            _ => return None,
        },
        "njx" if h.get(6..12)? == b"NJStar" => UntilNext,
        "ps" => {
            for at in 11..h.len().min(20) {
                if h[at] == b'\n' {
                    break;
                }
                if h[at..].starts_with(b"EPSF-") {
                    return Some(("eps", UntilNext));
                }
            }
            Marker(b"%%EOF")
        }
        "tivo" if h.get(28..34)? == b"<?xml " => return Some(("TiVo", UntilNext)),
        "tph" if printable(20) => UntilNext,
        "wee" if h.get(26..37)? == b"\nonMetaData" => UntilNext,
        // These C callbacks require just the full registration. Keep the
        // allowlist explicit so no new format can bypass its validator.
        "gp2" | "hr9" | "lso" | "mfa" | "mfg" | "mobi" | "mus" | "prt" | "pzf" | "vfb" | "vmg" => {
            UntilNext
        }
        "ab" | "abr" | "blend" | "emf" | "evt" | "oci" | "psp" => records::header(key, h, len)?,
        _ => return streams::header(key, h, len),
    };
    Some((key, check))
}

// PhotoRec uses E01_XXXXX beyond Z99. Keep a single alphanumeric suffix
// compatible with the output writer for these very large segment numbers.
pub(super) fn segment(n: u16) -> String {
    if n > 2199 {
        format!("E01{n:05}")
    } else {
        format!("{}{:02}", char::from(b'E' + (n / 100) as u8), n % 100)
    }
}

// file_dst.c scans a seven-byte unsigned decimal with sscanf. A failed
// conversion leaves the initialized count at zero. Empty input is EOF.
fn stitches(bytes: &[u8]) -> Option<u32> {
    let s = bytes.split(|&b| b == 0).next()?.trim_ascii_start();
    let (&first, rest) = s.split_first()?;
    let digits = if matches!(first, b'-' | b'+') {
        rest
    } else {
        s
    };
    let value = digits
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .fold(0, |n, b| 10 * n + u32::from(b - b'0'));
    Some(if first == b'-' {
        value.wrapping_neg()
    } else {
        value
    })
}

// file_lnk.c walks optional ID, location and string fields, then sized
// extra-data blocks. Every access stays inside PhotoRec's header window.
fn link(h: &[u8]) -> Option<u64> {
    if h.get(66..76)? != [0; 10] {
        return None;
    }
    let flags = le32(&h[20..]);
    let mut pos = 76usize;
    if flags & 1 != 0 {
        pos += 2 + usize::from(le16(h.get(pos..pos + 2)?));
    }
    if flags & 2 != 0 {
        let n = le32(h.get(pos..pos + 4)?);
        if n >= 0x1000_0000 {
            return None;
        }
        pos += n as usize;
    }
    let width = if flags & 128 != 0 { 2 } else { 1 };
    for bit in 2..=6 {
        if flags & (1 << bit) != 0 {
            pos += 2 + width * usize::from(le16(h.get(pos..pos + 2)?));
        }
    }
    while pos + 4 < h.len() {
        let n = le32(&h[pos..]) as usize;
        if n < 4 {
            return Some((pos + 4) as u64);
        }
        if n >= h.len() - 4 {
            return None;
        }
        pos += n;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Options, catalog};
    use std::collections::BTreeSet;

    #[test]
    fn every_header_prefix_is_bounded_and_opt_in() {
        let options = Options {
            extended: true,
            ..Default::default()
        };
        let mut keys = BTreeSet::new();
        for mut sig in catalog::signatures(&options)
            .unwrap()
            .into_iter()
            .filter(handles)
        {
            keys.insert(sig.key.clone());
            assert!(super::super::handles(&sig));
            assert!(!super::super::discovery_handles(&sig, false));
            let end = sig.offset + sig.magic.len();
            for fill in [0, 0xff] {
                let mut bytes = vec![fill; end.max(512)];
                bytes[sig.offset..end].copy_from_slice(&sig.magic);
                // A competing start or a user limit may leave any prefix
                // after the mandatory trigger. No callback may read past it.
                for n in end..=bytes.len() {
                    let _ = header(&sig, &bytes[..n], n);
                }
            }
            sig.structured = false;
            assert!(!super::super::handles(&sig));
        }
        assert_eq!(keys.len(), 96);
    }
}
