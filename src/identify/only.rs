//! Header-only fidentify checks from TestDisk's file_{ctg,dir,dsc,ext,fat,hfsp,mft}.c,
//! ext2_common.c and fat_common.c (Christophe GRENIER, GPL-2.0-or-later, see NOTICE).
//! A label here implies neither a complete volume nor a recoverable file.
use crate::View;
use std::io;

pub(super) fn identify(
    v: &View<'_>,
    hints: &[String],
) -> io::Result<Option<(&'static str, &'static str)>> {
    let enabled = |name: &str| hints.is_empty() || hints.iter().any(|hint| hint == name);
    // fidentify passes a 64 KiB callback window (including to DSC, which
    // requires a window >= 1024). Only bytes through DSC's MLT are inspected.
    // Match against the actual prefix, without synthesizing bytes past EOF.
    let mut prefix = [0u8; 591];
    let n = v.len().min(prefix.len() as u64) as usize;
    let b = &mut prefix[..n];
    v.read_at(0, b)?;

    // Upstream indexes registrations in increasing signature-offset order.
    let label = if enabled("fat") && fat_directory(b) {
        "fat"
    } else if enabled("mft") && mft(b) {
        "mft"
    } else if enabled("hfsp") && hfsp(b) {
        "hfsp"
    } else if enabled("ctg") && b.get(1..8) == Some(b":\\DCIM\\") {
        "ctg"
    } else if enabled("ext") && (ext_directory(b) || ext_superblock(b)) {
        "ext"
    } else if enabled("fat") && fat_boot(b) {
        "fat"
    } else if enabled("dsc") && b.get(588..591) == Some(b"MLT") {
        "dsc"
    } else {
        return Ok(None);
    };
    Ok(Some((label, label)))
}

// Callers first bound each record with first_chunk. Offsets are constants.
// Widen before arithmetic, including the sum of the two 16-bit USA fields.
fn le16(b: &[u8], p: usize) -> u64 {
    u16::from_le_bytes([b[p], b[p + 1]]) as u64
}
fn le32(b: &[u8], p: usize) -> u64 {
    u32::from_le_bytes([b[p], b[p + 1], b[p + 2], b[p + 3]]) as u64
}

fn fat_directory(b: &[u8]) -> bool {
    // ATTR_DIR (0x10) also excludes ATTR_EXT (0x0f).
    b.len() >= 44
        && &b[..11] == b".          "
        && &b[32..43] == b"..         "
        && b[11] & 0x10 != 0
        && b[43] & 0x10 != 0
}

fn mft(b: &[u8]) -> bool {
    let Some(b) = b.first_chunk::<32>() else {
        return false;
    };
    let attrs = le16(b, 20);
    let used = le32(b, 24);
    b.starts_with(b"FILE")
        && le16(b, 4) + le16(b, 6) <= attrs
        && attrs >= 42
        && attrs.is_multiple_of(8)
        && attrs < used
        && used <= le32(b, 28)
}

fn hfsp(b: &[u8]) -> bool {
    let Some(b) = b.first_chunk::<52>() else {
        return false;
    };
    let be32 = |p: usize| u32::from_be_bytes([b[p], b[p + 1], b[p + 2], b[p + 3]]);
    let size = be32(40);
    (b.starts_with(b"H+\0\x04") || b.starts_with(b"HX\0\x05"))
        && size != 0
        && size.is_multiple_of(512)
        && be32(48) <= be32(44)
}

fn ext_directory(b: &[u8]) -> bool {
    b.get(4..12) == Some(b"\x0c\0\x01\x02.\0\0\0") && b.get(18..24) == Some(b"\x02\x02..\0\0")
}

// test_EXT2(sb, NULL) skips the optional partition-size checks.
fn ext_superblock(bytes: &[u8]) -> bool {
    let Some(b) = bytes.first_chunk::<100>() else {
        return false;
    };
    if le16(b, 56) != 0xef53 {
        return false;
    }
    let mut blocks = le32(b, 4);
    let mut free = le32(b, 12);
    if le32(b, 96) & 0x80 != 0 {
        let Some(sb) = bytes.first_chunk::<348>() else {
            return false;
        };
        blocks |= le32(sb, 336) << 32;
        free |= le32(sb, 344) << 32;
    }
    blocks != 0
        && free <= blocks
        && le32(b, 16) <= le32(b, 0)
        && le16(b, 60) <= 3
        && le16(b, 58) <= 3
        && le32(b, 24) <= 6
        && le32(b, 32) != 0
}

// +fat selects both file_dir.c and file_fat.c. The latter validates the
// boot sector even when the file is shorter than the advertised volume.
fn fat_boot(b: &[u8]) -> bool {
    let Some(b) = b.first_chunk::<512>() else {
        return false;
    };
    let sector = le16(b, 11);
    let cluster = b[13] as u64;
    let fats = b[16] as u64;
    let jump = b[0] == 0xe9 || (b[0] == 0xeb && b[2] == 0x90);
    if !b.ends_with(b"\x55\xaa")
        || !jump
        || sector == 0
        || !sector.is_multiple_of(512)
        || !cluster.is_power_of_two()
        || !matches!(fats, 1 | 2)
        || !matches!(b[21], 0xf0 | 0xf8..=0xff)
    {
        return false;
    }
    let entries = le16(b, 17);
    let sectors16 = le16(b, 19);
    let sectors = if sectors16 == 0 {
        le32(b, 32)
    } else {
        sectors16
    };
    let fat16 = le16(b, 22);
    let length = if fat16 == 0 { le32(b, 36) } else { fat16 };
    let start = le16(b, 14) + fats * length + (entries * 32).div_ceil(sector);
    let Some(data) = sectors.checked_sub(start) else {
        return false;
    };
    let clusters = data / cluster;
    let needed = if clusters < 65525 {
        if fat16 == 0 || entries == 0 || !entries.is_multiple_of(16) {
            return false;
        }
        if clusters < 4085 {
            if fat16 > 256 {
                return false;
            }
            // Preserve the upstream integer rounding for packed FAT12 entries.
            (clusters + 2 + sector * 2 / 3 - 1) * 3 / 2 / sector
        } else {
            ((clusters + 2) * 2).div_ceil(sector)
        }
    } else {
        if sectors16 != 0 || entries != 0 || !(2..clusters + 2).contains(&le32(b, 44)) {
            return false;
        }
        ((clusters + 2) * 4).div_ceil(sector)
    };
    length >= needed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Cancel;
    use std::{fs, io::Write, path::Path, process::Command, sync::atomic::AtomicU64};

    // Each positive stops immediately after its last required field. Each
    // negative changes a single byte of that positive, leaving its length intact.
    struct Case {
        hint: &'static str,
        bytes: Vec<u8>,
        valid: bool,
    }
    fn cases() -> Vec<Case> {
        let mut samples = vec![];
        let mut add = |hint, bytes: &[u8], faults: &[(usize, u8)]| {
            samples.push(Case {
                hint,
                bytes: bytes.to_vec(),
                valid: true,
            });
            for &(at, replace) in faults {
                let mut bytes = bytes.to_vec();
                bytes[at] = replace;
                samples.push(Case {
                    hint,
                    bytes,
                    valid: false,
                });
            }
        };
        add("ctg", b"A:\\DCIM\\", &[(7, b'/')]);
        let mut dsc = [0; 591];
        dsc[588..].copy_from_slice(b"MLT");
        add("dsc", &dsc, &[(588, 0)]);

        let mut dir = [0; 44];
        dir[..12].copy_from_slice(b".          \x10");
        dir[32..].copy_from_slice(b"..         \x30");
        add("fat", &dir, &[(11, 0x0f), (33, b' '), (43, 0x20)]);

        let mut mft = [0; 32];
        mft[..8].copy_from_slice(b"FILE\x30\0\x03\0");
        mft[20] = 56;
        mft[24] = 96;
        mft[28..].copy_from_slice(&1024u32.to_le_bytes());
        add("mft", &mft, &[(4, 54), (20, 55), (24, 56), (29, 0)]);
        mft[4] = 40;
        mft[6] = 0;
        mft[20] = 48;
        add("mft", &mft, &[(20, 40)]);

        for magic in [b"H+\0\x04", b"HX\0\x05"] {
            let mut hfs = [0; 52];
            hfs[..4].copy_from_slice(magic);
            hfs[40..44].copy_from_slice(&4096u32.to_be_bytes());
            hfs[47] = 42;
            hfs[51] = 42;
            add("hfsp", &hfs, &[(3, 0), (42, 0), (43, 1), (51, 43)]);
        }

        let mut entries = [0; 24];
        entries[4..12].copy_from_slice(b"\x0c\0\x01\x02.\0\0\0");
        entries[18..].copy_from_slice(b"\x02\x02..\0\0");
        add("ext", &entries, &[(7, 0), (19, 0), (21, 0)]);

        let mut sb = [0; 348];
        sb[0] = 15;
        sb[4] = 20;
        sb[32] = 8;
        sb[56..58].copy_from_slice(b"\x53\xef");
        add(
            "ext",
            &sb[..100],
            &[
                (4, 0),
                (12, 21),
                (16, 16),
                (24, 7),
                (32, 0),
                (58, 4),
                (60, 4),
            ],
        );
        sb[4] = 0;
        sb[96] = 0x80;
        sb[336] = 1;
        sb[344] = 1;
        add("ext", &sb, &[(96, 0), (344, 2), (12, 1)]);

        let mut fat = [0; 512];
        fat[..3].copy_from_slice(b"\xeb\x3c\x90");
        fat[11..24].copy_from_slice(&[0, 2, 1, 1, 0, 2, 224, 0, 0x40, 0x0b, 0xf0, 9, 0]);
        fat[510..].copy_from_slice(b"\x55\xaa");
        add(
            "fat",
            &fat,
            &[
                (2, 0),
                (12, 0),
                (13, 3),
                (16, 3),
                (17, 33),
                (21, 0xf2),
                (22, 8),
                (23, 1),
            ],
        );
        fat[0] = 0xe9;
        fat[19..23].copy_from_slice(&[0, 128, 0xf8, 128]);
        add("fat", &fat, &[(17, 0), (22, 126)]);
        fat[17..21].fill(0);
        fat[22] = 0;
        fat[32..36].copy_from_slice(&70000u32.to_le_bytes());
        fat[36..40].copy_from_slice(&544u32.to_le_bytes());
        fat[44] = 2;
        add(
            "fat",
            &fat,
            &[(17, 16), (36, 24), (39, 255), (44, 1), (47, 1)],
        );
        samples
    }

    fn exercise(reference: Option<&Path>) -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("sample");
        let cancel = Cancel::default();
        let samples = cases();
        assert_eq!(samples.iter().filter(|s| s.valid).count(), 13);
        assert_eq!(samples.len(), 59);
        for (i, Case { hint, bytes, valid }) in samples.into_iter().enumerate() {
            fs::write(&path, &bytes)?;
            let file = fs::File::open(&path)?;
            let v = View::new(&file, 0, bytes.len() as u64, &cancel)?;
            let got = identify(&v, &[hint.to_owned()])?;
            assert_eq!(got, valid.then_some((hint, hint)), "{hint} case {i}");
            assert_eq!(identify(&v, &[])?, got);
            assert_eq!(identify(&v, &["png".into()])?, None);
            if valid {
                for len in 0..v.len() {
                    assert_eq!(
                        identify(&View::new(&file, 0, len, &cancel)?, &[])?,
                        None,
                        "{hint} case {i} truncated to {len}"
                    );
                }
            }
            if let Some(exe) = reference {
                let one = format!("+{hint}");
                let all = ["+ctg", "+dsc", "+ext", "+fat", "+hfsp", "+mft"];
                for filters in [&[one.as_str()][..], &all[..]] {
                    let output = Command::new(exe)
                        .current_dir(dir.path())
                        .env("HOME", dir.path())
                        .env("LC_ALL", "C")
                        .args(filters)
                        .arg("sample")
                        .output()?;
                    assert!(output.status.success(), "{output:?}");
                    let label = got.map_or("unknown", |(_, label)| label);
                    assert_eq!(
                        String::from_utf8_lossy(&output.stdout).trim(),
                        format!("sample: {label}"),
                        "{filters:?} case {i}"
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn header_checks() -> io::Result<()> {
        exercise(None)
    }

    #[test]
    #[ignore = "requires a trusted pinned fidentify build in REFERENCE_BIN"]
    fn compare_with_fidentify() -> io::Result<()> {
        let bin =
            std::env::var_os("REFERENCE_BIN").expect("set REFERENCE_BIN to TestDisk build/src");
        exercise(Some(&Path::new(&bin).join("fidentify").canonicalize()?))
    }

    #[test]
    fn mft_usa_fields_cannot_wrap() {
        let mut record = [0; 32];
        record[..8].copy_from_slice(b"FILE\xff\xff\x03\0");
        record[20] = 48;
        record[24] = 64;
        record[28] = 64;
        assert!(!mft(&record));
    }

    #[test]
    fn bounded_read_precedence_and_errors() -> io::Result<()> {
        let mut file = tempfile::tempfile()?;
        let mut input = [0; 1024];
        input[..8].copy_from_slice(b"S:\\DCIM\\");
        input[588..591].copy_from_slice(b"MLT");
        file.write_all(&input)?;
        let cancel = Cancel::default();
        let v = View::new(&file, 0, 1024, &cancel)?;
        let budget = AtomicU64::new(591);
        let bounded = v.clone().with_probe_budget(&budget);
        assert_eq!(identify(&bounded, &[])?, Some(("ctg", "ctg")));
        assert!(identify(&bounded, &[]).is_err());
        assert_eq!(identify(&v, &["dsc".into()])?, Some(("dsc", "dsc")));
        file.set_len(1)?;
        assert!(identify(&v, &[]).is_err());
        Ok(())
    }
}
