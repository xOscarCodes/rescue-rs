//! Forced partition architectures, inclusive geometry and TestDisk comparisons.
use rescue::{
    Cancel,
    disk::{Architecture, Layout, inspect, inspect_as},
};
use std::{fs, io, path::Path, process::Command};

const BLOCKS: usize = 4096;

fn put16(buf: &mut [u8], at: usize, n: u16) {
    buf[at..at + 2].copy_from_slice(&n.to_le_bytes());
}

fn put32(buf: &mut [u8], at: usize, n: u32) {
    buf[at..at + 4].copy_from_slice(&n.to_le_bytes());
}

fn put64(buf: &mut [u8], at: usize, n: usize) {
    buf[at..at + 8].copy_from_slice(&(n as u64).to_le_bytes());
}

// A hybrid disk carrying two deliberately distinct views. A protective entry
// covers only the first gap, leaving the Linux primary outside it.
fn hybrid(ss: usize) -> Vec<u8> {
    let mut b = vec![0; BLOCKS * ss];
    for (at, ty, start, count) in [(446, 0xee, 1u32, 127u32), (462, 0x83, 128, 512)] {
        let chs = |lba: u32| {
            [
                (lba / 16 % 16) as u8,
                (lba % 16 + 1) as u8,
                (lba / 256) as u8,
            ]
        };
        b[at + 1..at + 4].copy_from_slice(&chs(start));
        b[at + 4] = ty;
        b[at + 5..at + 8].copy_from_slice(&chs(start + count - 1));
        put32(&mut b, at + 8, start);
        put32(&mut b, at + 12, count);
    }
    put16(&mut b, 510, 0xaa55);
    let mut entries = [0; 128 * 128];
    entries[..16].copy_from_slice(&[
        0xaf, 0x3d, 0xc6, 0x0f, 0x83, 0x84, 0x72, 0x47, 0x8e, 0x79, 0x3d, 0x69, 0xd8, 0x47, 0x7d,
        0xe4,
    ]);
    entries[16..32].fill(0x77);
    put64(&mut entries, 32, 1024);
    put64(&mut entries, 40, 2047);
    entries[56..64].copy_from_slice(b"D\0a\0t\0a\0");
    let span = entries.len() / ss;
    let last = BLOCKS - 1;
    for (location, other, table) in [(1, last, 2), (last, 1, last - span)] {
        let h = &mut b[location * ss..][..ss];
        h[..8].copy_from_slice(b"EFI PART");
        put32(h, 8, 0x10000);
        put32(h, 12, 92);
        put64(h, 24, location);
        put64(h, 32, other);
        put64(h, 40, 2 + span);
        put64(h, 48, last - span - 1);
        h[56..72].fill(0x55);
        put64(h, 72, table);
        put32(h, 80, 128);
        put32(h, 84, 128);
        put32(h, 88, crc32fast::hash(&entries));
        let checksum = crc32fast::hash(&h[..92]);
        put32(h, 16, checksum);
        b[table * ss..][..entries.len()].copy_from_slice(&entries);
    }
    b
}

fn read(image: &Path, ss: usize, arch: Architecture) -> io::Result<Layout> {
    inspect_as(image, ss as u32, false, arch, &Cancel::default())
}

fn ranges(layout: &Layout) -> Vec<(u64, u64)> {
    layout
        .partitions
        .iter()
        .map(|p| (p.offset, p.size))
        .collect()
}

#[test]
fn hybrid_selects_one_table_in_each_sector_size() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let image = dir.path().join("hybrid.img");
    for ss in [512, 1024, 2048, 4096] {
        let b = hybrid(ss);
        fs::write(&image, &b)?;
        let unit = ss as u64;
        let gpt = read(&image, ss, Architecture::Gpt)?;
        assert_eq!(gpt.scheme, "GPT");
        assert!(gpt.warnings.is_empty());
        assert_eq!(ranges(&gpt), [(1024 * unit, 1024 * unit)]);
        assert_eq!(gpt.partitions[0].name, "Data");
        let auto = inspect(&image, ss as u32, false, &Cancel::default())?;
        assert_eq!(auto.partitions, gpt.partitions);
        assert!(serde_json::to_value(&auto)?.get("geometry").is_none());

        let mut mbr = read(&image, ss, Architecture::Mbr)?;
        assert_eq!(mbr.scheme, "MBR");
        assert_eq!(ranges(&mbr), [(unit, 127 * unit), (128 * unit, 512 * unit)]);
        assert_eq!(mbr.partitions[0].kind, "0xee");
        assert_eq!(mbr.partitions[0].source, "protective MBR");
        assert_eq!(mbr.partitions[0].filesystem, None);
        assert_eq!(mbr.partitions[1].kind, "0x83");
        assert!(mbr.warnings.iter().any(|w| w.contains("Protective")));
        assert!(!mbr.warnings.iter().any(|w| w.contains("no valid GPT")));
        mbr.set_geometry(16, 16)?;
        let geo = mbr.geometry.unwrap();
        assert_eq!(geo.cylinders, 16);
        let first = geo.ranges[0];
        assert_eq!(first.start.to_string(), "0/0/2");
        assert_eq!(first.end.to_string(), "0/7/16");
        let second = geo.ranges[1];
        assert_eq!((second.start_lba, second.end_lba), (128, 639));
        assert_eq!(second.start.to_string(), "0/8/1");
        assert_eq!(second.end.to_string(), "2/7/16");
        assert!(second.aligned);
        let whole = read(&image, ss, Architecture::None)?;
        assert_eq!(whole.scheme, "None");
        assert_eq!(ranges(&whole), [(0, b.len() as u64)]);
        assert_eq!(whole.partitions[0].filesystem, None);
        assert_eq!(fs::read(&image)?, b);
    }
    Ok(())
}

#[test]
fn corrupt_gpt_never_substitutes_a_different_table() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let image = dir.path().join("hybrid.img");
    let mut b = hybrid(512);
    b[512 + 16] ^= 1;
    fs::write(&image, &b)?;
    let recovered = read(&image, 512, Architecture::Gpt)?;
    assert_eq!(recovered.partitions[0].source, "backup GPT");
    assert!(recovered.warnings.iter().any(|w| w.contains("Primary")));
    b[(BLOCKS - 1) * 512 - 1] ^= 1;
    fs::write(&image, &b)?;
    let lost = read(&image, 512, Architecture::Gpt)?;
    assert_eq!(lost.scheme, "unknown");
    assert!(lost.partitions.is_empty());
    assert!(lost.warnings.iter().any(|w| w.contains("GPT")));
    let auto = read(&image, 512, Architecture::Auto)?;
    assert_eq!(auto.scheme, "MBR");
    assert_eq!(ranges(&auto), [(128 * 512, 512 * 512)]);
    assert!(auto.warnings.iter().any(|w| w.contains("no valid GPT")));

    // A surviving standalone volume can still be found under a lost table.
    let boot = &mut b[1024 * 512..];
    boot[3..11].copy_from_slice(b"NTFS    ");
    put16(boot, 11, 512);
    boot[13] = 1;
    put64(boot, 40, 31);
    put64(boot, 48, 4);
    put16(boot, 510, 0xaa55);
    fs::write(&image, &b)?;
    let deep = inspect_as(&image, 512, true, Architecture::Gpt, &Cancel::default())?;
    assert_eq!(deep.scheme, "unknown");
    assert_eq!(ranges(&deep), [(1024 * 512, 32 * 512)]);
    assert_eq!(deep.partitions[0].source, "volume scan");
    let deep = inspect_as(&image, 512, true, Architecture::None, &Cancel::default())?;
    assert_eq!(ranges(&deep), [(0, b.len() as u64), (1024 * 512, 32 * 512)]);
    assert!(deep.warnings.iter().any(|w| w.contains("overlap")));
    assert_eq!(fs::read(&image)?, b);
    Ok(())
}

#[test]
fn protective_markers_are_bounded_and_do_not_hide_an_embedded_volume() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let image = dir.path().join("protective.img");
    let mut b = vec![0; 128 * 512];
    put16(&mut b, 510, 0xaa55);
    b[450] = 0xee;
    put32(&mut b, 454, 1);
    put32(&mut b, 458, 127);
    let xfs = &mut b[512..];
    xfs[0..4].copy_from_slice(b"XFSB");
    xfs[4..8].copy_from_slice(&4096u32.to_be_bytes());
    xfs[8..16].copy_from_slice(&4u64.to_be_bytes());
    fs::write(&image, &b)?;
    let auto = read(&image, 512, Architecture::Auto)?;
    assert!(auto.partitions.is_empty());
    let marker = read(&image, 512, Architecture::Mbr)?;
    assert_eq!(marker.scheme, "MBR");
    assert_eq!(marker.partitions[0].filesystem, None);
    let deep = inspect_as(&image, 512, true, Architecture::Mbr, &Cancel::default())?;
    assert_eq!(deep.partitions.len(), 2);
    assert_eq!(deep.partitions[0].filesystem, None);
    assert_eq!(deep.partitions[1].filesystem.as_deref(), Some("XFS"));
    for (start, len) in [(0, 127), (1, 128), (1, 0), (1, u32::MAX), (u32::MAX, 1)] {
        put32(&mut b, 454, start);
        put32(&mut b, 458, len);
        fs::write(&image, &b)?;
        let invalid = read(&image, 512, Architecture::Mbr)?;
        assert!(invalid.partitions.is_empty());
        assert!(invalid.warnings.iter().any(|w| w.contains("invalid MBR")));
    }
    Ok(())
}

#[test]
fn geometry_preserves_partial_and_large_images_and_checks_bounds() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let image = dir.path().join("trailing.img");
    fs::write(&image, [0; 4097])?;
    let mut whole = read(&image, 4096, Architecture::None)?;
    whole.set_geometry(1, 1)?;
    let geo = whole.geometry.as_ref().unwrap();
    assert_eq!(geo.cylinders, 2);
    assert_eq!(geo.ranges[0].start.to_string(), "0/0/1");
    assert_eq!(geo.ranges[0].end.to_string(), "1/0/1");
    assert!(!geo.ranges[0].aligned);
    assert_eq!(ranges(&whole), [(0, 4097)]);
    let before = whole.geometry.clone();
    for (h, s) in [(0, 1), (256, 1), (1, 0)] {
        assert!(whole.set_geometry(h, s).is_err());
        assert_eq!(whole.geometry, before);
    }
    whole.size = u64::MAX;
    whole.partitions[0].size = whole.size;
    whole.set_geometry(255, u32::MAX)?;
    let geo = whole.geometry.as_ref().unwrap();
    assert_eq!(geo.ranges[0].end_lba, (u64::MAX - 1) / 4096);
    whole.partitions[0].offset = 1;
    assert!(whole.set_geometry(16, 63).is_err());
    whole.partitions[0].size = 0;
    assert!(whole.set_geometry(16, 63).is_err());
    Ok(())
}

#[test]
fn empty_tiny_cancelled_and_unsupported_inputs() -> io::Result<()> {
    use Architecture as A;
    let dir = tempfile::tempdir()?;
    let image = dir.path().join("truncated.img");
    let cancel = Cancel::default();
    cancel.cancel();
    for size in [0usize, 1, 511, 512, 1023, 2048, 4095, 4096] {
        fs::write(&image, vec![0; size])?;
        for arch in [
            A::Gpt,
            A::Mbr,
            A::Humax,
            A::Apm,
            A::None,
            A::Sun,
            A::Xbox,
            A::Bsd,
            A::Solaris,
        ] {
            assert!(inspect_as(&image, 512, false, arch, &cancel).is_err());
            assert!(read(&image, 1000, arch).is_err());
            let layout = read(&image, 4096, arch)?;
            if arch == A::None && size != 0 {
                assert_eq!(ranges(&layout), [(0, size as u64)]);
            } else {
                assert!(layout.partitions.is_empty());
                assert!(!layout.warnings.is_empty());
            }
        }
    }
    Ok(())
}

#[cfg(feature = "cli")]
#[test]
fn testdisk_partition_tokens_resolve_to_canonical_architectures() {
    use Architecture as A;
    use clap::ValueEnum;
    for (token, arch) in [
        ("partition_i386", A::Mbr),
        ("partition_gpt", A::Gpt),
        ("partition_humax", A::Humax),
        ("partition_mac", A::Apm),
        ("partition_none", A::None),
        ("partition_sun", A::Sun),
        ("partition_xbox", A::Xbox),
        ("i386", A::Mbr),
        ("intel", A::Mbr),
        ("efi", A::Gpt),
        ("mac", A::Apm),
        ("whole", A::None),
        ("vtoc", A::Solaris),
    ] {
        assert_eq!(A::from_str(token, false), Ok(arch));
    }
    for arch in A::value_variants() {
        let value = serde_json::to_value(arch).unwrap();
        assert_eq!(value, arch.to_possible_value().unwrap().get_name());
        assert_eq!(serde_json::from_value::<A>(value).unwrap(), *arch);
    }
    assert!(A::from_str("partition_invalid", false).is_err());
}

// APM, Xbox and one of two different labels in the first sector. APM's
// self-describing entries survive either replacement for its block zero.
fn mixed_legacy(humax: bool) -> Vec<u8> {
    let mut b = vec![0; BLOCKS * 512];
    for (sector, kind, start, size) in [
        (1, "Apple_partition_map", 1u32, 7u32),
        (2, "Apple_Free", 8, 248),
    ] {
        let map = &mut b[sector * 512..];
        map[..2].copy_from_slice(b"PM");
        map[4..8].copy_from_slice(&2u32.to_be_bytes());
        map[8..12].copy_from_slice(&start.to_be_bytes());
        map[12..16].copy_from_slice(&size.to_be_bytes());
        map[48..48 + kind.len()].copy_from_slice(kind.as_bytes());
    }
    b[0x600..0x604].copy_from_slice(b"BRFR");
    b[0x80000..0x80004].copy_from_slice(b"FATX");
    put32(&mut b, 0x80008, 32);
    put32(&mut b, 0x8000c, 1);
    if humax {
        b[450..454].copy_from_slice(&512u32.to_be_bytes());
        b[458..462].copy_from_slice(&256u32.to_be_bytes());
        put16(&mut b, 510, 0xaa55);
        for word in b[..512].as_chunks_mut::<4>().0 {
            word.reverse();
        }
    } else {
        b[143] = 0x83;
        b[436..438].copy_from_slice(&16u16.to_be_bytes());
        b[438..440].copy_from_slice(&16u16.to_be_bytes());
        b[444..448].copy_from_slice(&2u32.to_be_bytes());
        b[448..452].copy_from_slice(&256u32.to_be_bytes());
        b[508..510].copy_from_slice(&0xdabeu16.to_be_bytes());
        let sum = b[..510]
            .as_chunks::<2>()
            .0
            .iter()
            .fold(0u16, |sum, w| sum ^ u16::from_be_bytes(*w));
        b[510..512].copy_from_slice(&sum.to_be_bytes());
    }
    b
}

#[test]
fn forced_legacy_labels_bypass_precedence_but_keep_validation() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let image = dir.path().join("many-labels.img");
    for humax in [true, false] {
        let mut b = mixed_legacy(humax);
        fs::write(&image, &b)?;
        let auto = read(&image, 512, Architecture::Auto)?;
        assert_eq!(auto.scheme, "APM");
        assert_eq!(ranges(&auto), [(512, 7 * 512), (8 * 512, 248 * 512)]);
        let xbox = read(&image, 512, Architecture::Xbox)?;
        assert_eq!(xbox.scheme, "Xbox");
        assert_eq!(ranges(&xbox), [(0x80000, 0x180000)]);
        let label = if humax {
            Architecture::Humax
        } else {
            Architecture::Sun
        };
        let expected = if humax {
            (256 * 512, 512 * 512)
        } else {
            (512 * 512, 256 * 512)
        };
        assert_eq!(ranges(&read(&image, 512, label)?), [expected]);
        b[508] ^= 1;
        fs::write(&image, &b)?;
        let damaged = read(&image, 512, label)?;
        assert_eq!(damaged.scheme, "unknown");
        assert!(damaged.partitions.is_empty());
        assert!(!damaged.warnings.is_empty());
        assert_eq!(
            ranges(&read(&image, 512, Architecture::Apm)?),
            ranges(&auto)
        );
    }
    Ok(())
}

// Run TestDisk only on generated files. Its "analyse,backup" command records
// the current table (before searching) as numeric start/count pairs.
fn compare_testdisk(bytes: &[u8], ss: usize, arch: Architecture, token: &str) -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let image = dir.path().join("disk.img");
    fs::write(&image, bytes)?;
    let cmd = format!("partition_{token},geometry,H,16,S,16,N,{ss},analyse,backup");
    let result = Command::new(
        std::env::var_os("TESTDISK_BIN").expect("set TESTDISK_BIN to an absolute path"),
    )
    .current_dir(dir.path())
    .args(["/safe", "/log", "/cmd", "disk.img", &cmd])
    .output()?;
    let log = fs::read_to_string(dir.path().join("testdisk.log"))?;
    assert!(
        result.status.success() && log.contains("TestDisk exited normally"),
        "{cmd}\n{log}"
    );
    let backup = fs::read_to_string(dir.path().join("backup.log"))
        .unwrap_or_else(|err| panic!("{err} for {cmd}\n{log}"));
    let unit = ss as u64;
    let reference: Vec<_> = backup
        .lines()
        .skip(1)
        .map(|line| {
            let mut fields = line.split(',');
            let mut number = || {
                fields
                    .next()
                    .unwrap()
                    .split_once('=')
                    .unwrap()
                    .1
                    .trim()
                    .parse::<u64>()
                    .unwrap()
                    * unit
            };
            (number(), number())
        })
        .collect();
    let mut actual = read(&image, ss, arch)?;
    assert!(!reference.is_empty());
    assert_eq!(ranges(&actual), reference, "{cmd}\n{log}");
    actual.set_geometry(16, 16)?;
    let geo = actual.geometry.unwrap();
    assert!(
        backup.contains(&format!("CHS {} 16 16", geo.cylinders)),
        "{backup}"
    );
    if matches!(arch, Architecture::Mbr | Architecture::None) {
        let current = log
            .split_once("Current partition structure:")
            .unwrap()
            .1
            .split_once("Backup partition structure")
            .unwrap()
            .0;
        for r in geo.ranges {
            let suffix =
                format!("{} {} {}", r.start, r.end, r.end_lba - r.start_lba + 1).replace('/', " ");
            assert!(
                current.lines().any(|line| line
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .ends_with(&suffix)),
                "{cmd}\n{current}\n{suffix}"
            );
        }
    }
    assert_eq!(fs::read(image)?, bytes);
    Ok(())
}

#[test]
#[ignore = "requires TESTDISK_BIN pointing to upstream TestDisk (non-interactive build)"]
fn native_testdisk_architecture_and_chs_parity() -> io::Result<()> {
    use Architecture as A;
    for ss in [512, 1024, 2048, 4096] {
        let b = hybrid(ss);
        for (arch, token) in [(A::Mbr, "i386"), (A::Gpt, "gpt"), (A::None, "none")] {
            compare_testdisk(&b, ss, arch, token)?;
        }
    }
    let b = mixed_legacy(false);
    for (arch, token) in [(A::Apm, "mac"), (A::Sun, "sun"), (A::Xbox, "xbox")] {
        compare_testdisk(&b, 512, arch, token)?;
    }
    compare_testdisk(&mixed_legacy(true), 512, A::Humax, "humax")
}

// The first occupied slot need not have the lowest LBA. Recompute header
// and array checksums on both copies after inserting a second GPT partition.
fn sparse_gpt() -> Vec<u8> {
    let mut b = hybrid(512);
    for (header, table) in [(1, 2), (BLOCKS - 1, BLOCKS - 33)] {
        let array = &mut b[table * 512..][..128 * 128];
        array.copy_within(..128, 6 * 128);
        let other = &mut array[6 * 128..];
        other[16..32].fill(0x33);
        put64(other, 32, 128);
        put64(other, 40, 639);
        other[56..64].copy_from_slice(b"F\0a\0s\0t\0");
        let crc = crc32fast::hash(array);
        let h = &mut b[header * 512..][..92];
        put32(h, 88, crc);
        put32(h, 16, 0);
        let crc = crc32fast::hash(h);
        put32(h, 16, crc);
    }
    b
}

fn extended_mbr() -> Vec<u8> {
    let mut b = vec![0; BLOCKS * 512];
    for (lba, slot, kind, start, count) in [
        (0, 2, 0x83, 2048, 512),
        (0, 3, 0x0f, 128, 1792),
        (128, 0, 7, 1, 127),
        (128, 1, 0x0f, 384, 1408),
        (512, 0, 7, 1, 127),
        (512, 1, 0x0f, 512, 1280),
        (640, 0, 7, 1, 127),
    ] {
        let p = &mut b[lba * 512..];
        let index = 446 + 16 * slot;
        p[index + 4] = kind;
        put32(p, index + 8, start);
        put32(p, index + 12, count);
        put16(p, 510, 0xaa55);
    }
    b
}

#[test]
fn original_slot_order_and_photorec_selection_are_independent_of_sorting() -> io::Result<()> {
    use rescue::disk::{default_partition, select_partition};
    let dir = tempfile::tempdir()?;
    let image = dir.path().join("table.img");
    let c = Cancel::default();
    let pick = |a, n| select_partition(&image, 512, a, n, &c);
    let initial = |a| default_partition(&image, 512, a, &c);
    let orders = |a| -> io::Result<Vec<_>> {
        Ok(read(&image, 512, a)?
            .partitions
            .into_iter()
            .map(|p| p.order.unwrap())
            .collect())
    };
    use Architecture as A;
    let mut b = sparse_gpt();
    fs::write(&image, &b)?;
    assert_eq!(orders(A::Gpt)?, [7, 1]);
    assert_eq!(pick(A::Gpt, 1)?.name, "Data");
    assert_eq!(pick(A::Gpt, 7)?.name, "Fast");
    assert_eq!(initial(A::Auto)?, pick(A::Gpt, 7)?);
    assert!(pick(A::Gpt, 2).is_err());
    assert_eq!(pick(A::Gpt, 255)?.size, b.len() as u64);
    b[512 + 16] ^= 1;
    fs::write(&image, &b)?;
    assert_eq!(pick(A::Gpt, 7)?.source, "backup GPT");

    let mut b = extended_mbr();
    fs::write(&image, &b)?;
    assert_eq!(orders(A::Mbr)?, [5, 6, 7, 3]);
    assert!(pick(A::Mbr, 0).is_err());
    assert!(pick(A::Mbr, 1).is_err());
    assert_eq!(initial(A::Mbr)?, pick(A::Mbr, 4)?);
    for (number, source, lba, count) in [
        (3, "MBR", 2048, 512),
        (4, "MBR extended container", 128, 1792),
        (5, "EBR", 129, 127),
        (6, "EBR link", 512, 1408),
        (7, "EBR link", 640, 1280),
        (255, "whole image", 0, 4096),
    ] {
        let p = pick(A::Mbr, number)?;
        assert_eq!(p.order, Some(number));
        assert_eq!(p.source, source);
        assert_eq!((p.offset, p.size), (lba * 512, count * 512));
    }
    // The link target itself fits but its claimed length escapes the
    // extended container. No truncated or out-of-range selection is allowed.
    put32(&mut b, 128 * 512 + 462 + 12, 1409);
    fs::write(&image, &b)?;
    assert!(pick(A::Mbr, 6).is_err());
    assert!(pick(A::Mbr, 7).is_err());
    put32(&mut b, 494 + 12, u32::MAX);
    fs::write(&image, &b)?;
    assert!(pick(A::Mbr, 4).is_err());
    assert_eq!(initial(A::Mbr)?.order, Some(3));

    // Even a rejected nonempty logical entry consumes its slot.
    b = extended_mbr();
    put32(&mut b, 128 * 512 + 446 + 12, u32::MAX);
    fs::write(&image, &b)?;
    assert!(pick(A::Mbr, 5).is_err());
    assert_eq!(orders(A::Mbr)?, [6, 7, 3]);
    fs::write(&image, [0; 1024])?;
    assert_eq!(initial(A::Auto)?.size, 1024);
    assert_eq!(initial(A::None)?, pick(A::None, 255)?);
    assert!(pick(A::None, 1).is_err());
    assert!(pick(A::Gpt, u32::MAX).is_err());
    fs::write(&image, [])?;
    assert!(initial(A::None).is_err());
    assert!(pick(A::Mbr, 255).is_err());
    Ok(())
}

#[test]
#[ignore = "requires PHOTOREC_BIN pointing to upstream PhotoRec with /logjson"]
fn native_photorec_partition_selection() -> io::Result<()> {
    use Architecture as A;
    use rescue::disk::{default_partition, select_partition};
    let binary = std::env::var_os("PHOTOREC_BIN").expect("set PHOTOREC_BIN to an absolute path");
    let c = Cancel::default();
    let gpt = sparse_gpt();
    let ebr = extended_mbr();
    let legacy = mixed_legacy(false);
    let humax = mixed_legacy(true);
    for (bytes, arch, token, numbers) in [
        (&gpt, A::Gpt, "gpt", &[1, 7, 255][..]),
        (&gpt, A::Mbr, "i386", &[1, 2, 255]),
        (&gpt, A::None, "none", &[255]),
        (&ebr, A::Mbr, "i386", &[3, 4, 5, 6, 7, 255]),
        (&legacy, A::Sun, "sun", &[0, 255]),
        (&legacy, A::Apm, "mac", &[1, 2, 255]),
        (&legacy, A::Xbox, "xbox", &[1, 255]),
        (&humax, A::Humax, "humax", &[1, 255]),
    ] {
        let dir = tempfile::tempdir()?;
        let image = dir.path().join("disk.img");
        fs::write(&image, bytes)?;
        let mut cmd = format!("partition_{token}");
        let mut actual = vec![default_partition(&image, 512, arch, &c)?];
        for &n in numbers {
            cmd.push_str(&format!(",{n}"));
            actual.push(select_partition(&image, 512, arch, n, &c)?);
        }
        // No search token. Each matching selector emits a partition_info row.
        let output = Command::new(&binary)
            .current_dir(dir.path())
            .args(["/logjson", "trace.jsonl", "/cmd", "disk.img", &cmd])
            .output()?;
        assert!(output.status.success(), "{cmd} {output:?}");
        let log = fs::read_to_string(dir.path().join("trace.jsonl"))?;
        let mut reference = Vec::new();
        for line in log.lines() {
            let event: serde_json::Value = serde_json::from_str(line)?;
            if event["type"] == "partition_info" {
                reference.push((
                    event["part_offset"].as_u64().unwrap(),
                    event["part_size"].as_u64().unwrap(),
                ));
            }
        }
        let selected: Vec<_> = actual.iter().map(|p| (p.offset, p.size)).collect();
        assert_eq!(selected, reference, "{cmd}\n{log}");
        assert_eq!(fs::read(image)?, *bytes);
    }
    Ok(())
}
