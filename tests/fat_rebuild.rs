use rescue::{
    Cancel,
    boot::{compare_fat, rebuild_fat, repair_fat},
    fatvol,
};
use std::{fs, io, process::Command};

fn put16(b: &mut [u8], pos: usize, n: usize) {
    b[pos..pos + 2].copy_from_slice(&(n as u16).to_le_bytes());
}
fn put32(b: &mut [u8], pos: usize, n: usize) {
    b[pos..pos + 4].copy_from_slice(&(n as u32).to_le_bytes());
}
fn word(b: &[u8], pos: usize) -> usize {
    u16::from_le_bytes(b[pos..pos + 2].try_into().unwrap()) as usize
}

fn check(cmd: &mut Command) -> io::Result<()> {
    let out = cmd.output()?;
    assert!(out.status.success(), "{cmd:?} {out:?}");
    Ok(())
}

#[test]
#[ignore = "requires mkfs.fat, mmd, mcopy and fsck.fat"]
fn native_formatters() -> io::Result<()> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let cancel = Cancel::default();
    for (bits, length, ss) in [
        (12, 1440 << 10, 512),
        (16, 32 << 20, 512),
        (32, 64 << 20, 512),
        (16, 128 << 20, 4096),
    ] {
        let tmp = tempfile::tempdir()?;
        let source = tmp.path().join("volume");
        let rebuilt = tmp.path().join("rebuilt");
        let repaired = tmp.path().join("repaired");
        let data = tmp.path().join("file");
        let copied = tmp.path().join("copy");
        let mut image = fs::File::create_new(&source)?;
        image.set_len(length)?;
        drop(image);
        check(
            Command::new("mkfs.fat")
                .args([
                    "-F",
                    &bits.to_string(),
                    "-S",
                    &ss.to_string(),
                    "-n",
                    "REBUILT",
                ])
                .arg(&source),
        )?;
        check(
            Command::new("mmd")
                .arg("-i")
                .arg(&source)
                .args(["::ALPHA", "::ALPHA/BETA"]),
        )?;
        fs::write(
            &data,
            (0..70000).map(|n| (n % 251) as u8).collect::<Vec<_>>(),
        )?;
        check(
            Command::new("mcopy")
                .arg("-i")
                .arg(&source)
                .arg(&data)
                .arg("::ALPHA/BETA/TEST.BIN"),
        )?;
        let mut before = vec![0; ss];
        image = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&source)?;
        image.read_exact(&mut before)?;
        image.rewind()?;
        image.write_all(&vec![0; ss])?;
        if bits == 32 {
            image.seek(SeekFrom::Start(6 * ss as u64))?;
            image.write_all(&vec![0; ss])?;
        }
        drop(image);
        let result = rebuild_fat(&source, &rebuilt, 0, length, ss as u32, &cancel)?;
        eprintln!("{result}");
        let mut after = vec![0; ss];
        fs::File::open(&rebuilt)?.read_exact(&mut after)?;
        assert_eq!(before[11..24], after[11..24]);
        if bits == 32 {
            assert_eq!(before[32..52], after[32..52]);
        }
        check(Command::new("fsck.fat").arg("-n").arg(&rebuilt))?;
        // Erase the file's first link from the first table only.
        let first = word(&after, 14) * ss;
        let cluster = if bits == 32 { 5 } else { 4 };
        image = fs::OpenOptions::new().write(true).open(&rebuilt)?;
        image.seek(SeekFrom::Start((first + cluster * bits / 8) as u64))?;
        image.write_all(&[0])?;
        drop(image);
        eprintln!("{}", compare_fat(&rebuilt, 0, length, ss as u32, &cancel)?);
        repair_fat(&rebuilt, &repaired, 0, length, ss as u32, &cancel)?;
        check(Command::new("fsck.fat").arg("-n").arg(&repaired))?;
        check(
            Command::new("mcopy")
                .arg("-i")
                .arg(&repaired)
                .arg("::ALPHA/BETA/TEST.BIN")
                .arg(&copied),
        )?;
        assert_eq!(fs::read(&data)?, fs::read(&copied)?);
    }
    Ok(())
}

fn entry(d: &mut [u8], at: usize, name: &[u8; 11], attr: u8, first: usize, size: usize) {
    d[at..at + 11].copy_from_slice(name);
    d[at + 11] = attr;
    put16(d, at + 26, first);
    put32(d, at + 28, size);
}

fn link(t: &mut [u8], bits: usize, n: usize, value: usize) {
    let pos = n * bits / 8;
    match bits {
        12 => {
            let shift = n % 2 * 4;
            put16(
                t,
                pos,
                (word(t, pos) & !(0xfff << shift)) | ((value & 0xfff) << shift),
            );
        }
        16 => put16(t, pos, value),
        _ => put32(t, pos, value),
    }
}

fn fixture(bits: usize, ss: usize) -> Vec<u8> {
    // A fixed or clustered root, one child, and a fragmented file (6 -> 4).
    let spc = if bits == 16 { 2 } else { 1 };
    let count = if bits == 16 { 5000 } else { 1000 };
    let table = ((count + 2) * bits).div_ceil(8 * ss);
    let reserved = if bits == 32 { 32 } else { 2 };
    let fixed = if bits == 32 { 0 } else { 7 };
    let sectors = reserved + 2 * table + fixed + spc * count;
    let mut d = vec![0; sectors * ss];
    d[..11].copy_from_slice(b"\xeb\x3c\x90TESTIMG ");
    put16(&mut d, 11, ss);
    d[13] = spc as u8;
    put16(&mut d, 14, reserved);
    d[16] = 2;
    put16(&mut d, 17, fixed * ss / 32);
    d[21] = 0xf8;
    d[510..512].copy_from_slice(&[0x55, 0xaa]);
    if bits == 32 {
        put32(&mut d, 32, sectors);
        put32(&mut d, 36, table);
        put32(&mut d, 44, 2);
        put16(&mut d, 48, 1);
        put16(&mut d, 50, 6);
        d.copy_within(..ss, 6 * ss);
        for off in [ss, 7 * ss] {
            put32(&mut d, off, 0x4161_5252);
            put32(&mut d, off + 484, 0x6141_7272);
            put32(&mut d, off + 508, 0xaa55_0000);
        }
    } else {
        put16(&mut d, 19, sectors);
        put16(&mut d, 22, table);
    }
    let mask = (1usize << bits.min(28)) - 1;
    for at in [reserved * ss, (reserved + table) * ss] {
        let t = &mut d[at..];
        link(t, bits, 0, mask - 7);
        link(t, bits, 1, mask);
        if bits == 32 {
            link(t, bits, 2, mask);
        }
        link(t, bits, 3, mask);
        link(t, bits, 4, mask);
        link(t, bits, 6, 4);
    }
    let root = (reserved + 2 * table) * ss;
    let child = root + (fixed + spc) * ss;
    entry(&mut d, root, b"ARCHIVE    ", 8, 0, 0);
    entry(&mut d, root + 32, b"FOLDER     ", 16, 3, 0);
    entry(&mut d, child, b".          ", 16, 3, 0);
    entry(&mut d, child + 32, b"..         ", 16, 0, 0);
    entry(&mut d, child + 64, b"DATA    BIN", 32, 6, spc * ss + 7);
    d
}

fn erase(d: &mut [u8], ss: usize, bits: usize) {
    d[..ss].fill(0);
    if bits == 32 {
        d[6 * ss..7 * ss].fill(0);
    }
}

#[test]
fn missing_bpb_and_both_fat32_boot_records_on_embedded_volumes() -> io::Result<()> {
    let cancel = Cancel::default();
    for (bits, ss) in [(12, 512), (16, 512), (32, 512), (32, 4096)] {
        let dir = tempfile::tempdir()?;
        let src = dir.path().join("disk");
        let dst = dir.path().join("staged");
        let mut d = fixture(bits, ss);
        let length = d.len() as u64;
        let old = d[..ss].to_vec();
        erase(&mut d, ss, bits);
        let mut disk = vec![0x41; 3 * ss];
        disk.extend_from_slice(&d);
        disk.extend_from_slice(&[0xf5; 73]);
        fs::write(&src, &disk)?;
        let base = (3 * ss) as u64;
        let report = rebuild_fat(&src, &dst, base, length, ss as u32, &cancel)?;
        assert!(report.contains(&format!("FAT{bits}")));
        assert!(disk == fs::read(&src)?);
        let rebuilt = fs::read(&dst)?;
        let boot = &rebuilt[3 * ss..4 * ss];
        assert_eq!(boot[11..24], old[11..24]);
        assert_eq!(word(boot, 28), 3);
        let label = if bits == 32 { 71 } else { 43 };
        assert_eq!(&boot[label..label + 11], b"ARCHIVE    ");
        disk[3 * ss..4 * ss].copy_from_slice(boot);
        if bits == 32 {
            assert_eq!(old[32..52], boot[32..52]);
            disk[9 * ss..10 * ss].copy_from_slice(boot);
        }
        assert!(disk == rebuilt);
        let mut count = 0;
        fatvol::list(&dst, base, &cancel, |entry| {
            if !entry.directory {
                assert_eq!(entry.path, "/FOLDER/DATA.BIN");
                assert!(entry.recoverable);
                count += 1;
            }
        })?;
        assert_eq!(count, 1);
    }
    Ok(())
}

#[test]
fn repairs_either_copy_including_packed_odd_and_even_fat12_entries() -> io::Result<()> {
    let cancel = Cancel::default();
    for bits in [12, 16, 32] {
        let good = fixture(bits, 512);
        let first = word(&good, 14) * 512;
        let bytes = word(&good, if bits == 32 { 36 } else { 22 }) * 512;
        for i in 0..2 {
            let dir = tempfile::tempdir()?;
            let src = dir.path().join("disk");
            let dst = dir.path().join("staged");
            let mut d = good.clone();
            let at = first + i * bytes;
            link(&mut d[at..], bits, 3 + i, 0);
            fs::write(&src, &d)?;
            let len = d.len() as u64;
            let report = compare_fat(&src, 0, len, 512, &cancel)?;
            assert!(report.contains(&format!("table {} can repair table {}", 2 - i, i + 1)));
            repair_fat(&src, &dst, 0, len, 512, &cancel)?;
            assert!(d == fs::read(&src)?);
            assert!(good == fs::read(&dst)?);
            assert!(compare_fat(&dst, 0, len, 512, &cancel)?.contains("identical"));
        }
    }
    Ok(())
}

fn refuse(d: &[u8], rebuild: bool) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("disk");
    let dst = dir.path().join("out");
    fs::write(&src, d).unwrap();
    let action = if rebuild { rebuild_fat } else { repair_fat };
    assert!(action(&src, &dst, 0, d.len() as u64, 512, &Cancel::default()).is_err());
    assert!(fs::read(&src).unwrap() == d);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn rejects_intact_boot_backup_gpt_conflicts_missing_dots_and_different_tables() {
    let mut d = fixture(32, 512);
    refuse(&d, true);
    d[..512].fill(0);
    refuse(&d, true);
    d[6 * 512..7 * 512].fill(0);
    d[6 * 512] = 7;
    refuse(&d, true);
    d[6 * 512] = 0;
    d[512..520].copy_from_slice(b"EFI PART");
    refuse(&d, true);
    let mut d = fixture(12, 512);
    erase(&mut d, 512, 12);
    d[2 * 512 + 77] = 1;
    refuse(&d, true);
    d[2 * 512 + 77] = 0;
    d[(2 + 2 * 3 + 7 + 1) * 512] = 0;
    refuse(&d, true);
}

#[test]
fn rejects_loops_crosslinks_unclaimed_chains_and_ambiguous_repairs() {
    let good = fixture(32, 512);
    refuse(&good, false);
    for (n, to) in [(6, 6), (6, 3), (8, 0x0fff_ffff)] {
        let mut d = good.clone();
        erase(&mut d, 512, 32);
        for at in [32 * 512, 40 * 512] {
            link(&mut d[at..], 32, n, to);
        }
        refuse(&d, true);
    }
    for (n, to) in [(6, 7), (4, 0x0fff_fff7), (4, 0x0fff_fff8), (4, 0xffff_ffff)] {
        let mut d = good.clone();
        link(&mut d[32 * 512..], 32, n, to);
        refuse(&d, false);
    }
    let mut d = good.clone();
    d[40] = 0x80;
    d[6 * 512 + 40] = 0x80;
    d[32 * 512] = 0;
    refuse(&d, false);
}

#[test]
fn rejects_ambiguity_bounds_existing_paths_and_cancellation() -> io::Result<()> {
    let mut d = fixture(12, 512);
    erase(&mut d, 512, 12);
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk");
    let dst = dir.path().join("copy");
    let len = d.len() as u64;
    fs::write(&src, &d)?;
    let cancel = Cancel::default();
    for (base, length, ss) in [
        (0, len, 0),
        (1, len - 1, 512),
        (0, len + 512, 512),
        (u64::MAX - 511, len, 512),
    ] {
        assert!(rebuild_fat(&src, &dst, base, length, ss, &cancel).is_err());
    }
    assert!(rebuild_fat(&src, &src, 0, len, 512, &cancel).is_err());
    cancel.cancel();
    assert!(rebuild_fat(&src, &dst, 0, len, 512, &cancel).is_err());
    assert!(fs::read(&src)? == d);
    assert!(!dst.exists());

    // A second copy of the child at another heap offset fits equally well.
    let child = (2 + 2 * 3 + 7 + 1) * 512;
    d.copy_within(child..child + 512, child + 512);
    refuse(&d, true);
    Ok(())
}

#[test]
fn signature_only_recovery_keeps_identity_and_code() -> io::Result<()> {
    for bits in [12, 16] {
        let dir = tempfile::tempdir()?;
        let src = dir.path().join("disk");
        let dst = dir.path().join("recovered");
        let mut good = fixture(bits, 512);
        put32(&mut good, 39, 0x12345678);
        good[118] = 0xf4;
        let mut d = good.clone();
        d[510..512].fill(0);
        fs::write(&src, &d)?;
        rebuild_fat(&src, &dst, 0, d.len() as u64, 512, &Cancel::default())?;
        assert!(fs::read(&dst)? == good);
        assert!(fs::read(&src)? == d);
        d[3..11].copy_from_slice(b"-FVE-FS-");
        refuse(&d, true);
    }
    Ok(())
}

#[test]
fn refuses_unadvertised_backup_late_in_the_reserved_area() {
    let mut d = fixture(32, 512);
    d.splice(32 * 512..32 * 512, vec![0; 32 * 512]);
    let len = d.len() / 512;
    put16(&mut d, 14, 64);
    put32(&mut d, 32, len);
    put16(&mut d, 50, 41);
    d.copy_within(..512, 41 * 512);
    erase(&mut d, 512, 32);
    refuse(&d, true);
}

#[test]
fn differing_status_bits_or_padding_prevent_repair_even_with_bad_header() {
    let mut d = fixture(16, 512);
    d[2 * 512] = 0;
    d[2 * 512 + 3] = 0x7f;
    refuse(&d, false);
    d[2 * 512 + 3] = 0xff;
    let table_end = (2 + word(&d, 22)) * 512;
    d[table_end - 1] = 0x99;
    refuse(&d, false);
}
