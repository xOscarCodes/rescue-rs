//! Small, deterministic volumes with independently constructed metadata.
use rescue::{Cancel, boot::repair};
use std::{fs, io};

const BLOCKS: usize = 128;
const SS: usize = 512;

fn put16(b: &mut [u8], i: usize, x: usize) {
    b[i..i + 2].copy_from_slice(&(x as u16).to_le_bytes());
}
fn put32(b: &mut [u8], i: usize, x: usize) {
    b[i..i + 4].copy_from_slice(&(x as u32).to_le_bytes());
}
fn put64(b: &mut [u8], i: usize, x: u64) {
    b[i..i + 8].copy_from_slice(&x.to_le_bytes());
}

fn fat32(ss: usize, backup: usize) -> Vec<u8> {
    let mut d = vec![0; BLOCKS * ss];
    d[..11].copy_from_slice(b"\xeb\x58\x90MSWIN4.1");
    put16(&mut d, 11, ss);
    d[13] = 1;
    put16(&mut d, 14, 48);
    d[16] = 2;
    d[21] = 0xf8;
    put32(&mut d, 32, BLOCKS);
    put32(&mut d, 36, 1);
    put32(&mut d, 44, 2);
    put16(&mut d, 48, 1);
    put16(&mut d, 50, backup);
    d[66] = 0x29;
    put32(&mut d, 67, 0x1234);
    d[82..90].copy_from_slice(b"FAT32   ");
    put16(&mut d, 510, 0xaa55);
    for sector in [48, 49] {
        put32(&mut d, ss * sector, 0x0fff_fff8);
        put32(&mut d, ss * sector + 4, 0x0fff_ffff);
        put32(&mut d, ss * sector + 8, 0x0fff_ffff);
    }
    d.copy_within(0..ss, backup * ss);
    // Free-space hints can differ legitimately. Preserve both.
    for (at, free) in [(ss, 42), ((backup + 1) * ss, 77)] {
        put32(&mut d, at, 0x4161_5252);
        put32(&mut d, at + 484, 0x6141_7272);
        put32(&mut d, at + 488, free);
        put32(&mut d, at + 508, 0xaa55_0000);
    }
    d
}

fn exfat_checksum(d: &mut [u8], ss: usize) {
    let mut value = 0u32;
    for i in (0..106).chain(108..112).chain(113..11 * ss) {
        value = value.rotate_right(1).wrapping_add(u32::from(d[i]));
    }
    for i in (11 * ss..12 * ss).step_by(4) {
        put32(d, i, value as usize);
    }
}

fn exfat(ss: usize) -> Vec<u8> {
    let mut d = vec![0; BLOCKS * ss];
    d[..11].copy_from_slice(b"\xeb\x76\x90EXFAT   ");
    put64(&mut d, 72, BLOCKS as u64);
    put32(&mut d, 80, 24);
    put32(&mut d, 84, 1);
    put32(&mut d, 88, 25);
    put32(&mut d, 92, BLOCKS - 25);
    put32(&mut d, 96, 3);
    put32(&mut d, 100, 0x1234);
    put16(&mut d, 104, 0x100);
    d[108] = ss.ilog2() as u8;
    d[110] = 1;
    d[112] = 10;
    put16(&mut d, 510, 0xaa55);
    for n in 1..=8 {
        d[n * ss] = n as u8;
        put32(&mut d, (n + 1) * ss - 4, 0xaa55_0000);
    }
    exfat_checksum(&mut d, ss);
    d.copy_within(0..12 * ss, 12 * ss);
    put32(&mut d, 24 * ss, 0xffff_fff8);
    d[24 * ss + 4..24 * ss + 16].fill(0xff);
    d
}

fn ntfs() -> Vec<u8> {
    let mut d = vec![0; BLOCKS * SS];
    d[..11].copy_from_slice(b"\xeb\x52\x90NTFS    ");
    put16(&mut d, 11, SS);
    d[13] = 1;
    d[21] = 0xf8;
    put64(&mut d, 40, (BLOCKS - 1) as u64);
    put64(&mut d, 48, 16);
    put64(&mut d, 56, 64);
    d[64] = 246; // 1024-byte FILE records
    d[68] = 8;
    put64(&mut d, 72, 0x0abc_def0);
    put16(&mut d, 510, 0xaa55);
    d.copy_within(0..SS, (BLOCKS - 1) * SS);
    for n in [16, 64] {
        let r = &mut d[n * SS..];
        r[..4].copy_from_slice(b"FILE");
        put16(r, 4, 48);
        put16(r, 6, 3);
        put16(r, 20, 56);
        put16(r, 22, 1);
        put32(r, 24, 136);
        put32(r, 28, 1024);
        for offset in [48, 510, 1022] {
            put16(r, offset, 0x1234);
        }
        put32(r, 56, 0x80);
        put32(r, 60, 72);
        r[64] = 1;
        put64(r, 80, 31);
        put16(r, 88, 64);
        r[120..124].copy_from_slice(&[0x11, 32, 16, 0]);
        put32(r, 128, 0xffff_ffff);
    }
    d
}

fn success(input: &[u8], original: &[u8], ss: usize, description: &str) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("disk");
    let dst = dir.path().join("copy");
    let embed = |volume: &[u8]| [&vec![0x91; 2 * ss], volume, &[0x92; 99]].concat();
    let disk = embed(input);
    fs::write(&src, &disk).unwrap();
    let run = || {
        repair(
            &src,
            &dst,
            2 * ss as u64,
            input.len() as u64,
            ss as u32,
            &Cancel::default(),
        )
    };
    assert!(run().unwrap().contains(description));
    assert_eq!(run().unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    assert!(fs::read(&src).unwrap() == disk);
    assert!(fs::read(&dst).unwrap() == embed(original));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

fn refuse(input: &[u8]) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("disk");
    let dst = dir.path().join("copy");
    fs::write(&src, input).unwrap();
    let result = repair(
        &src,
        &dst,
        0,
        input.len() as u64,
        SS as u32,
        &Cancel::default(),
    );
    assert!(result.is_err(), "{result:?}");
    assert!(fs::read(src).unwrap() == input);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn fat32_self_locating_backup_and_reserved_sectors() {
    for (ss, at) in [(512, 6), (1024, 15), (2048, 2), (4096, 42)] {
        let original = fat32(ss, at);
        let mut damaged = original.clone();
        if at < 32 {
            damaged[..ss].fill(0);
        } else {
            damaged[510] = 0; // explicit pointer survives
        }
        success(&damaged, &original, ss, "FAT32 primary");
        let mut damaged = original.clone();
        damaged[at * ss..(at + 1) * ss].fill(0xff);
        success(&damaged, &original, ss, "FAT32 backup");
    }
}

#[test]
fn fat32_refuses_stale_invalid_and_conflicting_metadata() {
    let mut d = fat32(SS, 6);
    refuse(&d);
    let mut no_backup = d.clone();
    put16(&mut no_backup, 50, 0);
    refuse(&no_backup);
    d[67] ^= 1; // two structurally valid, divergent copies
    refuse(&d);
    d[510] = 0; // still a different serial number
    refuse(&d);
    d[..SS].fill(0);
    for (at, value) in [
        (50, 5),
        (50, 48),
        (50, 1),
        (13, 3),
        (44, 80),
        (32, 127),
        (40, 0x82),
    ] {
        let mut bad = d.clone();
        bad[SS * 6 + at] = value;
        refuse(&bad);
    }
    put32(&mut d, 48 * SS + 8, 3); // the two FATs disagree
    refuse(&d);
    d[6 * SS + 40] = 0x81; // mirroring explicitly disabled
    let mut original = d.clone();
    original.copy_within(6 * SS..7 * SS, 0);
    success(&d, &original, SS, "FAT32 primary");
}

#[test]
fn ntfs_respects_the_last_sector_and_checks_both_mft_copies() {
    let original = ntfs();
    let mut d = original.clone();
    d[..SS].fill(0);
    success(&d, &original, SS, "NTFS primary");
    let backup = (BLOCKS - 1) * SS;
    for (offset, value) in [
        (40, 128),
        (48, u64::MAX),
        (56, 16),
        (64, 0),
        (68, 0),
        (80, 42),
    ] {
        let mut bad = d.clone();
        put64(&mut bad, backup + offset, value);
        refuse(&bad);
    }
    let mut swapped = d.clone();
    put64(&mut swapped, backup + 48, 64);
    put64(&mut swapped, backup + 56, 16);
    refuse(&swapped);
    for offset in [16 * SS + 510, 64 * SS + 1022, 16 * SS + 122, 64 * SS + 120] {
        let mut bad = d.clone();
        bad[offset] ^= 1;
        refuse(&bad);
    }
    let mut d = original.clone();
    d[backup + 510] = 0;
    success(&d, &original, SS, "NTFS backup");
    let mut d = original;
    d[3..11].copy_from_slice(b"-FVE-FS-");
    refuse(&d);
}

#[test]
fn exfat_restores_full_regions_and_preserves_live_fields() {
    for ss in [512, 4096] {
        let original = exfat(ss);
        let mut d = original.clone();
        d[12 * ss..24 * ss].fill(0);
        success(&d, &original, ss, "exFAT backup");
        let mut d = original.clone();
        d[..12 * ss].fill(0);
        success(&d, &original, ss, "exFAT primary");
        let mut expected = original;
        expected[106] = 2;
        expected[112] = 87;
        let mut d = expected.clone();
        d[6 * ss + 76] ^= 1;
        success(&d, &expected, ss, "exFAT primary");
        let mut d = expected.clone();
        d[12 * ss - 1] ^= 1; // every checksum word must match
        success(&d, &expected, ss, "exFAT primary");
    }
}

#[test]
fn exfat_rejects_checksum_failure_and_authenticated_bad_geometry() {
    let mut d = exfat(SS);
    let mut texfat = d.clone();
    texfat[110] = 2;
    exfat_checksum(&mut texfat, SS);
    refuse(&texfat);
    d[12 * SS..24 * SS].fill(0);
    d[9 * SS] ^= 1;
    refuse(&d);
    for (at, byte) in [
        (11, 1),
        (80, 23),
        (84, 0),
        (88, 24),
        (92, 200),
        (96, 1),
        (108, 255),
        (109, 255),
        (110, 2),
        (112, 200),
        (SS * 2 - 2, 0),
    ] {
        let mut bad = d.clone();
        bad[at] = byte;
        exfat_checksum(&mut bad, SS);
        refuse(&bad);
    }
}

#[test]
fn refuses_ambiguous_backups_unrelated_data_and_partition_tables() {
    let mut d = fat32(SS, 6);
    d[..SS].fill(0);
    d.copy_within(6 * SS..7 * SS, 12 * SS);
    put16(&mut d, 12 * SS + 50, 12);
    refuse(&d);
    d[12 * SS..13 * SS].fill(0);
    d[SS..SS + 8].copy_from_slice(b"EFI PART");
    refuse(&d);
    d[..SS].fill(0x13);
    d[SS..SS + 8].fill(0);
    refuse(&d);
}

#[test]
fn refuses_wrong_ranges_overflow_aliases_and_cancellation() {
    let mut d = ntfs();
    d[..SS].fill(0);
    let length = d.len() as u64;
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("disk");
    let dst = dir.path().join("copy");
    fs::write(&src, &d).unwrap();
    let cancel = Cancel::default();
    for (base, len, ss) in [
        (0, 0, 0),
        (0, length, 256),
        (0, length, 4096),
        (1, length - 1, 512),
        (0, length - 512, 512),
        (0, length + 512, 512),
        (u64::MAX - 511, length, 512),
    ] {
        assert!(repair(&src, &dst, base, len, ss, &cancel).is_err());
    }
    assert!(repair(&src, &src, 0, length, 512, &cancel).is_err());
    cancel.cancel();
    assert!(repair(&src, &dst, 0, length, 512, &cancel).is_err());
    assert!(fs::read(src).unwrap() == d);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
#[ignore = "requires mkfs.fat, mkfs.exfat with --sector-size and mkntfs"]
fn native_formatters() -> io::Result<()> {
    use std::{
        io::{Read, Write},
        process::Command,
    };
    for ss in [512, 4096] {
        for (tool, args, sectors) in [
            ("mkfs.fat", &["-F", "32", "-S"][..], 1),
            ("mkfs.exfat", &["--sector-size"][..], 12),
            ("mkntfs", &["-FQ", "-s"][..], 1),
        ] {
            let dir = tempfile::tempdir()?;
            let src = dir.path().join("volume");
            let dst = dir.path().join("copy");
            let length = 64 << 20;
            fs::File::create(&src)?.set_len(length)?;
            let output = Command::new(tool)
                .args(args)
                .arg(ss.to_string())
                .arg(&src)
                .output()?;
            assert!(output.status.success(), "{tool} {ss} {output:?}");
            let mut before = vec![0; ss * sectors];
            fs::File::open(&src)?.read_exact(&mut before)?;
            fs::OpenOptions::new()
                .write(true)
                .open(&src)?
                .write_all(&vec![0; before.len()])?;
            let report = repair(&src, &dst, 0, length, ss as u32, &Cancel::default())
                .unwrap_or_else(|e| panic!("{tool} {ss}: {e}"));
            eprintln!("{tool} {ss} {report}");
            let mut after = vec![0; before.len()];
            fs::File::open(&dst)?.read_exact(&mut after)?;
            assert!(before == after);
            assert_eq!(fs::metadata(&dst)?.len(), length);
            rescue::filesystem::list(&dst, 0, &Cancel::default(), |_| {})?;
        }
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn late_publication_failure_preserves_dangling_link_and_removes_staging_file() {
    let mut d = ntfs();
    d[..SS].fill(0);
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("disk");
    let dst = dir.path().join("copy");
    let missing = dir.path().join("absent");
    fs::write(&src, &d).unwrap();
    std::os::unix::fs::symlink(&missing, &dst).unwrap();
    let result = repair(&src, &dst, 0, d.len() as u64, SS as u32, &Cancel::default());
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    assert!(fs::read(src).unwrap() == d);
    assert_eq!(fs::read_link(dst).unwrap(), missing);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

fn three_sectors(ss: usize) -> Vec<u8> {
    let mut d = fat32(ss, 6);
    for n in [2, 8] {
        d[n * ss..n * ss + 8].copy_from_slice(b"BOOTCONT");
        put16(&mut d, n * ss + 510, 0xaa55);
    }
    d
}

#[test]
fn fat32_three_sector_regions_restore_in_both_directions() {
    for ss in [512, 1024, 2048, 4096] {
        for n in [0, 6] {
            let mut original = three_sectors(ss);
            let mut damaged = original.clone();
            damaged[n * ss..(n + 3) * ss].fill(if n == 0 { 0 } else { 0xff });
            original[(n + 1) * ss + 488..(n + 1) * ss + 496].fill(0xff);
            success(&damaged, &original, ss, "third boot sector");
        }
    }
}

#[test]
fn fat32_companion_only_preserves_independent_hints_and_restores_signatures() {
    let original = three_sectors(SS);
    for n in [0, 6] {
        for index in [0, 484, 508] {
            let mut damaged = original.clone();
            damaged[(n + 1) * SS + index] ^= 0x41;
            success(&damaged, &original, SS, "FSInfo");
        }
        let mut damaged = original.clone();
        damaged[(n + 2) * SS + 511] = 0;
        success(&damaged, &original, SS, "third boot sector");
    }
    refuse(&original);
}

#[test]
fn fat32_companions_require_reserved_space_matching_data_and_known_layout() {
    let mut damaged = three_sectors(SS);
    damaged[2 * SS..3 * SS].fill(0x13);
    refuse(&damaged);
    damaged[..SS].fill(0);
    let mut primary = damaged.clone();
    primary.copy_within(6 * SS..7 * SS, 0);
    success(&damaged, &primary, SS, "FAT32 primary");
    let mut damaged = three_sectors(SS);
    damaged[SS..2 * SS].fill(0);
    damaged[7 * SS + 3] ^= 0x44;
    refuse(&damaged);
    let mut damaged = three_sectors(SS);
    damaged[SS + 10] = 1;
    damaged[SS + 508] ^= 0x10;
    refuse(&damaged);
    let mut damaged = three_sectors(SS);
    damaged[SS..2 * SS].fill(0);
    damaged[6 * SS + 67] ^= 0x35;
    refuse(&damaged);
    let mut damaged = fat32(SS, 47);
    // A backup at the last reserved sector has no room for companions.
    // Move both FAT headers back over the fixture's out-of-region FSInfo.
    for n in [48, 49] {
        damaged[n * SS..(n + 1) * SS].fill(0);
        put32(&mut damaged, n * SS, 0x0fff_fff8);
        put32(&mut damaged, n * SS + 4, 0x0fff_ffff);
        put32(&mut damaged, n * SS + 8, 0x0fff_ffff);
    }
    let expected = damaged.clone();
    damaged[47 * SS..48 * SS].fill(0);
    success(&damaged, &expected, SS, "FAT32 backup");
}

#[test]
#[ignore = "requires mkfs.fat and fsck.fat"]
fn native_fat32_fsinfo() -> io::Result<()> {
    use std::{io::Write, process::Command};
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("volume");
    let dst = temp.path().join("copy");
    let length = 64 << 20;
    fs::File::create_new(&src)?.set_len(length)?;
    assert!(
        Command::new("mkfs.fat")
            .args(["-F", "32"])
            .arg(&src)
            .status()?
            .success()
    );
    fs::OpenOptions::new()
        .write(true)
        .open(&src)?
        .write_all(&[0; 3 * SS])?;
    let report = repair(&src, &dst, 0, length, 512, &Cancel::default())?;
    assert!(report.contains("FSInfo"));
    let checked = Command::new("fsck.fat").arg("-n").arg(&dst).output()?;
    assert!(checked.status.success(), "{checked:?}");
    Ok(())
}

// Leave more than another volume's worth of space after each boot copy.
// A forward-only scan would erroneously return a partition at that copy.
fn deep(disk: &[u8], ss: usize) -> io::Result<Vec<rescue::disk::Partition>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("disk");
    fs::write(&path, disk)?;
    let layout = rescue::disk::inspect(&path, ss as u32, true, &Cancel::default())?;
    assert!(fs::read(path)? == disk);
    Ok(layout.partitions)
}

#[test]
fn deep_discovers_embedded_boot_copies_without_forward_duplicates() -> io::Result<()> {
    for (fs, ss, copy, sectors, volume) in [
        ("FAT32", SS, 6, 1, fat32(SS, 6)),
        ("FAT32", 4096, 42, 1, fat32(4096, 42)),
        ("NTFS", SS, BLOCKS - 1, 1, ntfs()),
        ("exFAT", SS, 12, 12, exfat(SS)),
        ("exFAT", 4096, 12, 12, exfat(4096)),
    ] {
        let at = if fs == "exFAT" && ss == 4096 {
            (4 << 20) - ss // checksum crosses a scan window boundary
        } else {
            (BLOCKS + copy) * ss
        };
        let base = at - copy * ss;
        let end = base + volume.len();
        let mut disk = vec![0; end + volume.len()];
        disk[base..end].copy_from_slice(&volume);
        let healthy = deep(&disk, ss)?;
        assert_eq!(healthy.len(), 1, "{healthy:?}");
        assert_eq!(healthy[0].offset, base as u64);
        assert_eq!(healthy[0].source, "volume scan");
        disk[base..base + sectors * ss].fill(0);
        for n in [end, disk.len()] {
            let found = deep(&disk[..n], ss)?;
            assert_eq!(found.len(), 1, "{fs} {ss} {found:?}");
            assert_eq!(found[0].offset, base as u64);
            assert_eq!(found[0].size, volume.len() as u64);
            assert_eq!(found[0].filesystem.as_deref(), Some(fs));
            assert_eq!(
                found[0].source,
                format!("{fs} backup boot sector at byte {at}")
            );
        }
        assert!(deep(&disk[..end - 1], ss)?.is_empty());
        let bad = match fs {
            "FAT32" => base + 48 * ss + 8,  // root chain
            "NTFS" => base + 64 * ss + 510, // mirror fixup
            _ => at + 11 * ss,              // backup region checksum
        };
        disk[bad] ^= 1;
        assert!(deep(&disk, ss)?.is_empty());
    }
    Ok(())
}

#[test]
fn deep_respects_hidden_sectors_and_table_bounds() -> io::Result<()> {
    let start = 8;
    let mut disk = vec![0; (start + 2 * BLOCKS) * SS];
    disk[start * SS..(start + BLOCKS) * SS].copy_from_slice(&fat32(SS, 6));
    disk[start * SS..(start + 1) * SS].fill(0);
    let copy = (start + 6) * SS;
    put32(&mut disk, copy + 28, start + 1);
    assert!(deep(&disk, SS)?.is_empty());
    put32(&mut disk, copy + 28, start);
    disk[start * SS + 3..start * SS + 11].copy_from_slice(b"-FVE-FS-");
    assert!(deep(&disk, SS)?.is_empty());
    disk[start * SS..(start + 1) * SS].fill(0);
    put16(&mut disk, 510, 0xaa55);
    disk[450] = 0x0c;
    put32(&mut disk, 454, start);
    put32(&mut disk, 458, BLOCKS + 1);
    let found = deep(&disk, SS)?;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].filesystem.as_deref(), Some("FAT32"));
    assert_eq!(found[0].size, ((BLOCKS + 1) * SS) as u64);
    assert_eq!(
        found[0].source,
        format!("MBR + FAT32 backup boot sector at byte {copy}")
    );
    put32(&mut disk, 458, BLOCKS - 1);
    let small = deep(&disk, SS)?;
    assert_eq!(small.len(), 1);
    assert_eq!(small[0].filesystem, None);
    Ok(())
}

#[test]
fn deep_limits_independent_reads_for_dense_untrusted_boot_records() {
    let sample = fat32(SS, 6);
    let disk = sample[..SS].repeat(256);
    let err = deep(&disk, SS).unwrap_err();
    assert!(err.to_string().contains("too many boot-copy probes"));
}
