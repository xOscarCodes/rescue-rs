//! Label-only fallback for fidentify, after the normal parsers decline a file.
//! Ported from TestDisk file_{axp,che,exr,fbx,fds,flac,lz,lzo,nes,ogg,pcap,plist,
//! tar,txt,vault}.c, filegen.c and fidentify.c (GPL-2.0-or-later, see NOTICE).
use crate::View;
use std::io;

const BLOCK: usize = 65536;
type Label = (&'static str, &'static str);

pub(super) fn identify(v: &View<'_>, hints: &[String], check: bool) -> io::Result<Option<Label>> {
    let enabled = |hint: &str| hints.is_empty() || hints.iter().any(|h| h == hint);
    let mut header = [0; 265];
    let n = v.len().min(header.len() as u64) as usize;
    let b = &mut header[..n];
    v.read_at(0, b)?;

    // The longer AXP registration wins before the shared UTF-16 XML
    // prefix. Failure of its footer check must not fall through to XML.
    const AXP: &str = "\u{feff}<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n<VFNGDocument>";
    if b.starts_with(b"\xff\xfe")
        && enabled("axp")
        && b.get(..112).is_some_and(|head| {
            head.iter()
                .copied()
                .eq(AXP.encode_utf16().flat_map(u16::to_le_bytes))
        })
    {
        const END: &[u8; 34] = b"<\0/\0V\0F\0N\0G\0D\0o\0c\0u\0m\0e\0n\0t\0>\0\r\0\n\0";
        let keep = !check || (v.len() >= 146 && has_footer(v, v.len(), END)?);
        return Ok(keep.then_some(("axp", "axp")));
    }
    if let Some((family, label)) = prefix(b)
        && enabled(if family == "fasttxt" { "tx?" } else { family })
    {
        // A failed file check ends identification. It doesn't retry at a
        // later signature offset. At byte zero no parent file is active.
        let keep = !check
            || match family {
                "fds" => b.len() >= 5 && v.len() >= 16 + u64::from(b[4]) * 65500,
                "nes" => {
                    b.len() >= 6 && v.len() >= 16 + u64::from(b[4]) * 16384 + u64::from(b[5]) * 8192
                }
                "flac" => flac(v)?,
                "ogg" => ogg(v)?,
                "fbx" => fbx(v)?,
                "vault" => vault(v)?,
                // CHE always returns an offset >= 25 (even on its first short
                // block). The HTML and MOL2 signatures already supply the ten
                // valid text bytes needed for a nonzero data check. The remaining
                // registrations have no data/file check, so even EXR's minimum
                // size is not enforced by fidentify.
                _ => true,
            };
        return Ok(keep.then_some((family, label)));
    }

    // file_tar.c's first six digit comparisons use ||, accepting every
    // byte. Only the two terminator tests constrain the checksum format.
    // No file check is installed. This does not verify a TAR checksum.
    if enabled("tar")
        && (b.get(257..263) == Some(b"ustar\0") || b.get(257..265) == Some(b"ustar  \0"))
        && (b[154] == 0 || b[155] == b' ')
    {
        return Ok(Some(("tar", "tar")));
    }
    Ok(None)
}

fn prefix(b: &[u8]) -> Option<Label> {
    let family = if b.starts_with(b"Compucon EOS Design File") {
        "che"
    } else if b.starts_with(b"v/1\x01\x02") {
        "exr"
    } else if b.starts_with(b"Kaydara FBX Binary  ") {
        "fbx"
    } else if b.starts_with(b"FDS\x1a") {
        "fds"
    } else if b.starts_with(b"fLaC\0") || b.starts_with(b"fLaC\x80") {
        "flac"
    } else if b.starts_with(b"LZIP\x01") {
        "lz"
    } else if b.starts_with(b"\x89LZO\0\r\n\x1a\n") {
        "lzo"
    } else if b.starts_with(b"NES\x1a") {
        "nes"
    } else if b.starts_with(b"OggS\0") {
        let theora = b.get(28..35) == Some(b"\x80theora") || b.get(120..127) == Some(b"\x80theora");
        return Some(("ogg", if theora { "ogv" } else { "ogg" }));
    } else if b.starts_with(b"\xd4\xc3\xb2\xa1\x01\0") || b.starts_with(b"\xd4\xc3\xb2\xa1\x02\0") {
        "pcap"
    } else if b.starts_with(b"bplist00") {
        "plist"
    } else if b.starts_with(b"SafeBootEncVol1\0\x01\x01") {
        "vault"
    } else if b.starts_with(b"\n<!DOCTYPE html")
        || ((b.starts_with(b"<!DOCTYPE html") || b.starts_with(b"<!DOCTYPE HTML"))
            && b.get(14).is_some_and(|&x| x != 0))
    {
        return Some(("fasttxt", "html"));
    } else if b.starts_with(b"\xff\xfe<\0?\0x\0m\0l\0 \0v\0e\0r\0s\0i\0o\0n\0=\0") {
        return Some(("fasttxt", "xml"));
    } else if b.starts_with(b"@<TRIPOS>MOLECULE") {
        return Some(("fasttxt", "mol2"));
    } else {
        return None;
    };
    Some((family, family))
}

// Walk a bounded prefix in 64 KiB chunks with enough lookahead to finish
// any header starting in this chunk. No lookahead beyond the view is read.
fn chunks(
    v: &View<'_>,
    end: u64,
    extra: usize,
    mut visit: impl FnMut(u64, &[u8]) -> Option<bool>,
) -> io::Result<Option<bool>> {
    let mut buf = vec![0; BLOCK + extra];
    for pos in (0..end).step_by(BLOCK) {
        let n = (end - pos).min(buf.len() as u64) as usize;
        v.read_at(pos, &mut buf[..n])?;
        if let Some(result) = visit(pos, &buf[..n]) {
            return Ok(Some(result));
        }
    }
    Ok(None)
}

fn fbx(v: &View<'_>) -> io::Result<bool> {
    // file_search_footer leaves small files unchanged. For larger files
    // file_rsearch starts with the whole 4096-byte page before len - 237.
    if v.len() <= 237 {
        return Ok(true);
    }
    let end = (v.len() - 237)
        .div_ceil(4096)
        .saturating_mul(4096)
        .min(v.len());
    has_footer(v, end, &[0; 11])
}

fn has_footer(v: &View<'_>, end: u64, footer: &[u8]) -> io::Result<bool> {
    Ok(chunks(v, end, footer.len() - 1, |_, b| {
        memchr::memmem::find(b, footer).map(|_| true)
    })?
    .is_some())
}

fn vault(v: &View<'_>) -> io::Result<bool> {
    // With no terminator data_check_vault sets the calculated size to the
    // next block boundary. file_check_size then accepts only aligned inputs.
    if v.len().is_multiple_of(BLOCK as u64) {
        return Ok(true);
    }
    Ok(chunks(v, v.len(), 28, |_, b| {
        b.windows(29)
            .any(|s| s[0] == b'-' && s[5] == b'-' && s[10] == b'-' && s[15] == b'-' && s[28] == 0)
            .then_some(true)
    })?
    .is_some())
}

// The C callbacks see 64 KiB blocks. A header in the last few bytes
// waits for the following block, which may never be delivered.
fn last_block_end(len: u64) -> u64 {
    len.div_ceil(BLOCK as u64).saturating_mul(BLOCK as u64)
}

fn flac(v: &View<'_>) -> io::Result<bool> {
    if v.len() < 8 {
        return Ok(false);
    }
    let mut next = 4;
    let stop = last_block_end(v.len()) - 4;
    let result = chunks(v, v.len(), 3, |pos, b| {
        while next < stop && next < v.len() && next - pos < BLOCK as u64 {
            let header = &b[(next - pos) as usize..];
            let kind = header[0];
            if kind & 0x7f == 0x7f {
                return Some(false);
            }
            let Some(&[_, a, b, c]) = header.first_chunk::<4>() else {
                return Some(true);
            };
            let size = u32::from_be_bytes([0, a, b, c]) as u64;
            // Upstream minimum is 4 + first metadata size, not 8 + size.
            if next == 4 && v.len() < 4 + size {
                return Some(false);
            }
            if kind & 0x80 != 0 {
                return Some(true);
            }
            next = next.saturating_add(4 + size);
        }
        None
    })?;
    // An unterminated chain is allowed. No file_check_size is installed.
    Ok(result.unwrap_or(true))
}

fn ogg(v: &View<'_>) -> io::Result<bool> {
    let mut next = 0;
    let stop = last_block_end(v.len()) - 282;
    let result = chunks(v, v.len(), 281, |pos, b| {
        while next < stop && next < v.len() && next - pos < BLOCK as u64 {
            let page = &b[(next - pos) as usize..];
            if !page.starts_with(b"OggS\0") {
                return Some(next > 0);
            }
            let Some(&count) = page.get(26) else {
                return Some(false);
            };
            let Some(lacing) = page.get(27..27 + count as usize) else {
                return Some(false);
            };
            let size = 27 + u64::from(count) + lacing.iter().map(|&n| u64::from(n)).sum::<u64>();
            if size > v.len() - next {
                return Some(false);
            }
            next += size;
        }
        None
    })?;
    Ok(result.unwrap_or(next > 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Cancel;
    use std::{fs, path::Path, process::Command, sync::atomic::AtomicU64};

    struct Case {
        hint: &'static str,
        bytes: Vec<u8>,
        plain: Option<Label>,
        checked: Option<Label>,
    }

    fn cases() -> Vec<Case> {
        let mut cases = vec![];
        let mut add = |family: &'static str,
                       ext: &'static str,
                       bytes: Vec<u8>,
                       plain: bool,
                       checked: bool| {
            cases.push(Case {
                hint: if family == "fasttxt" { "tx?" } else { family },
                bytes,
                plain: plain.then_some((family, ext)),
                checked: checked.then_some((family, ext)),
            });
        };
        // Match the all-registration comparison corpus and break each
        // signature in turn. The index pins the upstream callback variant.
        let rules: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../signatures.json")).unwrap();
        for (i, family, ext) in [
            (56, "che", "che"),
            (132, "exr", "exr"),
            (140, "fbx", "fbx"),
            (144, "fds", "fds"),
            (150, "flac", "flac"),
            (151, "flac", "flac"),
            (256, "lz", "lz"),
            (268, "lzo", "lzo"),
            (331, "nes", "nes"),
            (336, "ogg", "ogg"),
            (344, "pcap", "pcap"),
            (345, "pcap", "pcap"),
            (355, "plist", "plist"),
            (453, "tar", "tar"),
            (454, "tar", "tar"),
            (538, "fasttxt", "html"),
            (557, "fasttxt", "xml"),
            (562, "fasttxt", "mol2"),
            (733, "vault", "vault"),
        ] {
            let rule = &rules[i];
            assert_eq!(rule["key"], family);
            let at = rule["offset"].as_u64().unwrap() as usize;
            let hex = rule["hex"].as_str().unwrap();
            let mut bytes = vec![0; BLOCK];
            for j in (0..hex.len()).step_by(2) {
                bytes[at + j / 2] = u8::from_str_radix(&hex[j..j + 2], 16).unwrap();
            }
            add(family, ext, bytes.clone(), true, true);
            bytes[at] ^= 0x80;
            add(family, ext, bytes, false, false);
        }

        for (family, header, end) in [
            ("fds", b"FDS\x1a\x01".as_slice(), 16 + 65500),
            ("nes", b"NES\x1a\x01\x01", 16 + 16384 + 8192),
        ] {
            let mut bytes = header.to_vec();
            bytes.resize(end, 0);
            add(family, family, bytes.clone(), true, true);
            bytes.pop();
            add(family, family, bytes, true, false);
        }

        let mut fbx = b"Kaydara FBX Binary  ".to_vec();
        fbx.resize(237, 1);
        add("fbx", "fbx", fbx.clone(), true, true);
        fbx.resize(BLOCK + 500, 1);
        add("fbx", "fbx", fbx.clone(), true, false);
        fbx[BLOCK - 5..BLOCK + 6].fill(0);
        add("fbx", "fbx", fbx, true, true);

        let mut vault = b"SafeBootEncVol1\0\x01\x01".to_vec();
        vault.resize(BLOCK + 20, 1);
        add("vault", "vault", vault.clone(), true, false);
        vault[BLOCK - 9..].copy_from_slice(b"-0123-4567-8901-123456789abc\0");
        add("vault", "vault", vault, true, true);

        add("flac", "flac", b"fLaC\x80\0\0\x05".to_vec(), true, false);
        add("flac", "flac", b"fLaC\x80\0\0\x04".to_vec(), true, true);
        let mut flac = b"fLaC\0\0\xff\xf7".to_vec();
        flac.resize(BLOCK + 5, 0);
        flac[BLOCK - 1] = 0x7f;
        add("flac", "flac", flac.clone(), true, false);
        flac[BLOCK - 1] = 0x80;
        add("flac", "flac", flac, true, true);

        let mut ogg = b"OggS\0".to_vec();
        ogg.resize(26, 0);
        ogg.extend_from_slice(b"\x01\x07\x80theora");
        add("ogg", "ogv", ogg.clone(), true, true);
        ogg.extend_from_slice(b"OggS\0");
        add("ogg", "ogv", ogg.clone(), true, false);
        ogg.resize(120, 0);
        ogg.extend_from_slice(b"\x80theora");
        ogg[28] = 0;
        add("ogg", "ogv", ogg.clone(), true, true);
        ogg[27] = 200;
        add("ogg", "ogv", ogg, true, false);

        let mut tar = vec![0; 512];
        tar[0] = b'x';
        tar[257..263].copy_from_slice(b"ustar\0");
        tar[148..156].copy_from_slice(b"invalid!");
        add("tar", "tar", tar.clone(), false, false);
        tar[155] = b' ';
        add("tar", "tar", tar, true, true);
        add(
            "fasttxt",
            "html",
            b"<!DOCTYPE html\0".to_vec(),
            false,
            false,
        );
        add("fasttxt", "html", b"<!DOCTYPE HTML>".to_vec(), true, true);
        let mut axp = "\u{feff}<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n<VFNGDocument>"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        axp.resize(BLOCK, 0);
        add("axp", "axp", axp.clone(), true, false);
        axp.truncate(BLOCK - 2);
        axp.extend(
            "</VFNGDocument>\r\n"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        add("axp", "axp", axp, true, true);
        cases
    }

    fn exercise(reference: Option<&Path>) -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("sample");
        let cancel = Cancel::default();
        let cases = cases();
        assert_eq!(cases.len(), 61);
        for (i, case) in cases.into_iter().enumerate() {
            fs::write(&path, &case.bytes)?;
            let file = fs::File::open(&path)?;
            let v = View::new(&file, 0, case.bytes.len() as u64, &cancel)?;
            let hint = case.hint;
            for (check, expected) in [(false, case.plain), (true, case.checked)] {
                let result = identify(&v, &[hint.into()], check)?;
                assert_eq!(result, expected, "{i} {hint} check={check}");
                assert_eq!(identify(&v, &[], check)?, expected);
                assert_eq!(identify(&v, &["png".into()], check)?, None);
                let mut comparisons = vec![(vec![format!("+{hint}")], result)];
                if hint == "axp" {
                    let xml = identify(&v, &["tx?".into()], check)?;
                    assert_eq!(xml, Some(("fasttxt", "xml")));
                    assert_eq!(identify(&v, &["tx?".into(), "axp".into()], check)?, result);
                    comparisons.push((vec!["+tx?".into()], xml));
                    comparisons.push((vec!["+tx?".into(), "+axp".into()], result));
                    comparisons.push((vec![], result));
                }
                if let Some(exe) = reference {
                    for (selectors, result) in comparisons {
                        let mut cmd = Command::new(exe);
                        cmd.current_dir(dir.path())
                            .env("HOME", dir.path())
                            .env("LC_ALL", "C");
                        if check {
                            cmd.arg("--check");
                        }
                        let output = cmd.args(&selectors).arg("sample").output()?;
                        assert!(output.status.success(), "{output:?}");
                        let text = String::from_utf8_lossy(&output.stdout);
                        let label = text
                            .strip_prefix("sample: ")
                            .unwrap()
                            .split_whitespace()
                            .next();
                        assert_eq!(
                            label,
                            Some(result.map_or("unknown", |(_, ext)| ext)),
                            "{i} {selectors:?} check={check} {text}"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn labels() -> io::Result<()> {
        exercise(None)
    }

    #[test]
    #[ignore = "requires pinned fidentify in REFERENCE_BIN"]
    fn compare_with_fidentify() -> io::Result<()> {
        let bin =
            std::env::var_os("REFERENCE_BIN").expect("set REFERENCE_BIN to TestDisk build/src");
        exercise(Some(&Path::new(&bin).join("fidentify").canonicalize()?))
    }

    #[test]
    fn bounded_checks() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("sample");
        let mut b = b"fLaC\0\0\xff\xf7".to_vec();
        b.resize(BLOCK + 1, 0);
        fs::write(&path, &b)?;
        let file = fs::File::open(&path)?;
        let cancel = Cancel::default();
        let v = View::new(&file, 0, b.len() as u64, &cancel)?;
        let budget = AtomicU64::new(265);
        assert!(identify(&v.clone().with_probe_budget(&budget), &[], true).is_err());
        assert!(identify(&v, &[], true)?.is_some());
        for len in 0..=265 {
            let short = View::new(&file, 0, len, &cancel)?;
            assert_eq!(identify(&short, &[], true)?, None);
        }
        Ok(())
    }
}
