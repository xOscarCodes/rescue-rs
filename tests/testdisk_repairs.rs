//! All native writes here are to private, generated, disposable images.
use rescue::{
    Cancel,
    ntfs::MftStatus,
    testdisk_cmd::{Event, RepairReport, Report, parse},
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    path::Path,
    process::{Command, Stdio},
};

#[path = "common/boot.rs"]
mod boot;
#[path = "common/hfs.rs"]
mod hfs;
#[path = "common/ntfs.rs"]
mod ntfs;

use boot::{SS, exfat, fat32, put16, put32};
const REBUILD: &str = "partition_i386,advanced,2,boot,rebuildbs,write";
const REBUILD_NO_CONFIRM: &str = "partition_i386,advanced,2,boot,rebuildbs,noconfirm,write";
const ROOT: &str = "partition_none,options,expert,advanced,boot,initroot";

fn run(script: &str, src: &Path, dst: &Path, bytes: u64) -> io::Result<RepairReport> {
    let cmd = parse(script)?;
    assert!(cmd.needs_output());
    let report = cmd.execute(src, Some(dst), 1, bytes, &Cancel::default(), |_| Ok(()))?;
    let Report::Repaired(r) = report else {
        panic!("{report:?}")
    };
    assert_eq!(r.bytes, bytes);
    let action = if script.ends_with(",write") {
        "rebuildbs"
    } else {
        script.rsplit(',').next().unwrap()
    };
    assert_eq!(serde_json::to_value(r.repair)?, action);
    Ok(r)
}

fn success(script: &str, damaged: &[u8], expected: &[u8]) -> io::Result<RepairReport> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("original");
    let dst = temp.path().join("copy");
    assert!(damaged != expected);
    fs::write(&src, damaged)?;
    let report = run(script, &src, &dst, damaged.len() as u64)?;
    assert!(fs::read(&src)? == damaged);
    assert!(fs::read(&dst)? == expected, "{script}");
    assert_eq!(fs::read_dir(temp.path())?.count(), 2);
    Ok(report)
}

fn refuse(script: &str, image: &[u8]) -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("original");
    let dst = temp.path().join("copy");
    fs::write(&src, image)?;
    let cmd = parse(script)?;
    assert!(cmd.needs_output());
    let result = cmd.execute(
        &src,
        Some(&dst),
        1,
        u64::MAX,
        &Cancel::default(),
        |_| Ok(()),
    );
    assert!(result.is_err(), "{script} unexpectedly produced {result:?}");
    assert!(fs::read(&src)? == image);
    assert_eq!(fs::read_dir(temp.path())?.count(), 1);
    Ok(())
}

fn embedded(volume: &[u8], sector: usize, base: usize, kind: u8) -> Vec<u8> {
    let mut disk = vec![0; base];
    disk[510..512].copy_from_slice(&[0x55, 0xaa]);
    disk[466] = kind; // MBR slot 2
    put32(&mut disk, 470, base / sector);
    put32(&mut disk, 474, volume.len() / sector);
    disk.extend_from_slice(volume);
    disk.extend_from_slice(&[0x87; 113]); // trailing, unaligned evidence
    disk
}

#[test]
fn boot_copy_requires_matching_donor_and_preserves_neighbors() -> io::Result<()> {
    use ntfs::{BASE, CLUSTERS};
    let ntfs = ntfs::fixture(SS);
    for (fs, sector, backup, kind, volume) in [
        ("fat", SS, 6 * SS, 0x0c, fat32(SS, 6)),
        ("fat", 4096, 42 * 4096, 0x0c, fat32(4096, 42)),
        ("exFAT", 4096, 12 * 4096, 7, exfat(4096)),
        (
            "ntfs",
            SS,
            CLUSTERS * SS,
            7,
            ntfs[BASE..BASE + (CLUSTERS + 1) * SS].to_vec(),
        ),
    ] {
        let base = 2 * sector;
        let disk = embedded(&volume, sector, base, kind);
        let cmd = |direction| {
            format!("partition_i386,geometry,N,{sector},advanced,2,boot,{direction}{fs}")
        };
        for (at, good, wrong) in [(0, "backup", "original"), (backup, "original", "backup")] {
            let mut damaged = disk.clone();
            damaged[base + at..base + at + sector].fill(0);
            refuse(&cmd(good), &disk)?; // identical copies
            refuse(&cmd(wrong), &damaged)?;
            let report = success(&cmd(good), &damaged, &disk)?;
            assert_eq!(
                (report.offset, report.length),
                (base as u64, volume.len() as u64)
            );
            if fs == "ntfs" {
                let script = cmd(good).replace("boot,", "boot,noconfirm,");
                success(&script, &damaged, &disk)?;
                refuse(&script, &disk)?;
            }
        }
    }
    Ok(())
}

#[test]
fn rejects_ambiguous_copies_unrelated_formats_and_unverified_donors() -> io::Result<()> {
    let script = "partition_none,advanced,boot,backupfat";
    let mut disk = fat32(SS, 6);
    disk[67] ^= 1; // divergent but valid serials
    refuse(script, &disk)?;
    disk[510] = 0; // damaged record still has conflicting identity
    refuse(script, &disk)?;
    disk[..SS].fill(0);
    for option in ["backupexFAT", "backupntfs", "repairmft", "repairfat"] {
        refuse(&format!("partition_none,advanced,boot,{option}"), &disk)?;
    }
    refuse("partition_none,advanced,superblock,backuphfsp", &disk)?;
    disk.copy_within(6 * SS..7 * SS, 38 * SS);
    put16(&mut disk, 38 * SS + 50, 38);
    refuse(script, &disk)?; // a second, self-identifying FAT32 backup
    let mut disk = exfat(SS);
    disk[..12 * SS].fill(0);
    disk[23 * SS + 4] ^= 1; // damaged checksum sector
    refuse("partition_none,advanced,boot,backupexFAT", &disk)?;
    Ok(())
}

#[test]
fn valid_fat32_primaries_do_not_override_the_companion_donor() -> io::Result<()> {
    let disk = fat32(SS, 6);
    let mut damaged = disk.clone();
    damaged[SS] ^= 1; // one broken FSInfo signature, retain primary hints
    refuse("partition_none,advanced,boot,originalfat", &damaged)?;
    let r = success("partition_none,advanced,boot,backupfat", &damaged, &disk)?;
    assert!(r.detail.contains("FSInfo"));
    Ok(())
}

#[test]
fn hfs_requires_one_matching_header_and_independent_metadata() -> io::Result<()> {
    use hfs::{BACKUP, BASE, LEN, PRIMARY};
    let original = "partition_i386,advanced,2,superblock,originalhfsp";
    let backup = "partition_i386,advanced,2,superblock,backuphfsp";
    for sig in [b"BD".as_slice(), b"H+\0\x04", b"HX\0\x05"] {
        let fixture = hfs::fixture(sig);
        let disk = embedded(&fixture[BASE..BASE + LEN], SS, BASE, 0xaf);
        for (at, good, wrong) in [(PRIMARY, backup, original), (BACKUP, original, backup)] {
            let mut damaged = disk.clone();
            damaged[at..at + 512].fill(0);
            refuse(good, &disk)?;
            refuse(wrong, &damaged)?;
            let report = success(good, &damaged, &disk)?;
            assert_eq!(
                report.sha256.unwrap(),
                format!("{:x}", Sha256::digest(&disk))
            );
            let bitmap = if sig == b"BD" { 3 * SS } else { 4096 };
            damaged[BASE + bitmap] = 0;
            refuse(good, &damaged)?;
        }
    }
    Ok(())
}

#[test]
fn mft_does_not_depend_on_a_healthy_record_zero_on_both_sides() -> io::Result<()> {
    use ntfs::{BASE, CLUSTERS, MIRROR, PRIMARY};
    let script = "partition_i386,advanced,2,boot,repairmft";
    let fixture = ntfs::fixture(SS);
    let disk = embedded(&fixture[BASE..BASE + (CLUSTERS + 1) * SS], SS, BASE, 7);
    refuse(script, &disk)?;
    for (cluster, status) in [
        (PRIMARY, MftStatus::RepairPrimary),
        (MIRROR, MftStatus::RepairMirror),
    ] {
        let mut damaged = disk.clone();
        damaged[BASE + cluster * SS + 8] ^= 1; // plausible log sequence
        refuse(script, &damaged)?;
        damaged[BASE + cluster * SS + 510] ^= 1; // torn first record
        let report = success(script, &damaged, &disk)?.mft.unwrap();
        assert_eq!(report.status, status);
        assert_eq!(report.differing_records, [0]);
        damaged[BASE + CLUSTERS * SS + 99] ^= 1;
        refuse(script, &damaged)?;
        put32(&mut damaged, 474, CLUSTERS);
        refuse(script, &damaged)?;
    }
    Ok(())
}

#[test]
fn fat_mirrors_and_erased_fixed_root_use_separate_commands() -> io::Result<()> {
    let script = "partition_none,advanced,boot,repairfat";
    let disk = fat32(SS, 6);
    refuse(script, &disk)?;
    for table in [48, 49] {
        let mut damaged = disk.clone();
        put32(&mut damaged, table * SS + 8, 2); // root self-link
        success(script, &damaged, &disk)?;
        refuse(ROOT, &damaged)?;
        put32(&mut damaged, table * SS + 8, 3); // plausible competing link
        refuse(script, &damaged)?;
    }
    let mut disk = vec![0; 64 * SS];
    disk[..11].copy_from_slice(b"\xeb\x3c\x90TESTFAT ");
    put16(&mut disk, 11, SS);
    disk[13] = 1;
    put16(&mut disk, 14, 1);
    disk[16] = 2;
    put16(&mut disk, 17, SS / 32);
    put16(&mut disk, 19, 64);
    disk[21] = 0xf8;
    put16(&mut disk, 22, 1);
    put16(&mut disk, 510, 0xaa55);
    for i in [SS, 2 * SS] {
        disk[i..i + 3].copy_from_slice(&[0xf8, 0xff, 0xff]);
    }
    refuse(ROOT, &disk)?;
    let mut damaged = disk.clone();
    damaged[3 * SS..4 * SS].fill(0xff);
    success(ROOT, &damaged, &disk)?;
    damaged[3 * SS] = 0xe5;
    refuse(ROOT, &damaged)
}

#[test]
fn scripts_cannot_bypass_image_limits_cancel_or_no_clobber() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source.img");
    let dst = temp.path().join("copy.img");
    let mut disk = embedded(&fat32(SS, 6), SS, 2 * SS, 0x0c);
    disk[2 * SS..3 * SS].fill(0);
    fs::write(&src, &disk)?;
    let cmd = parse("partition_i386,advanced,2,boot,backupfat")?;
    let bytes = disk.len() as u64;
    let cancel = Cancel::default();
    for (path, count, size) in [
        (None, 1, bytes),
        (Some(&src), 1, bytes),
        (Some(&dst), 0, bytes),
        (Some(&dst), 1, bytes - 1),
    ] {
        assert!(
            cmd.execute(
                &src,
                path.map(|p| p.as_path()),
                count,
                size,
                &cancel,
                |_| Ok(())
            )
            .is_err()
        );
        assert_eq!(fs::read_dir(temp.path())?.count(), 1);
    }
    cancel.cancel();
    assert!(
        cmd.execute(&src, Some(&dst), 1, bytes, &cancel, |_| Ok(()))
            .is_err()
    );
    assert!(!dst.exists());
    fs::write(&dst, b"keep")?;
    assert!(
        cmd.execute(&src, Some(&dst), 1, bytes, &Cancel::default(), |_| Ok(()))
            .is_err()
    );
    assert_eq!(fs::read(&dst)?, b"keep");
    assert_eq!(fs::read(&src)?, disk);
    Ok(())
}

#[cfg(feature = "cli")]
#[test]
fn read_only_command_refuses_repairs_and_copy_reports_exact_action() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let disk = exfat(SS);
    let mut damaged = disk.clone();
    damaged[..12 * SS].fill(0);
    fs::write(temp.path().join("bad.img"), &damaged)?;
    let run = |cmd: &str, flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rescue"))
            .current_dir(temp.path())
            .args([
                "--json",
                cmd,
                "bad.img",
                "partition_none,advanced,boot,backupexFAT",
            ])
            .args(flags)
            .output()
    };
    for cmd in ["testdisk", "/cmd", "testdisk-copy"] {
        assert!(!run(cmd, &[])?.status.success());
        assert_eq!(fs::read_dir(temp.path())?.count(), 1);
    }
    let result = run("testdisk-copy", &["-o", "good.img"])?;
    assert!(result.status.success(), "{result:?}");
    let v: serde_json::Value = serde_json::from_slice(&result.stdout)?;
    assert_eq!(v["event"], "summary");
    assert_eq!(v["data"]["repair"], "backupexFAT");
    assert_eq!(v["data"]["bytes"], disk.len());
    assert_eq!(fs::read(temp.path().join("good.img"))?, disk);
    assert_eq!(fs::read(temp.path().join("bad.img"))?, damaged);
    Ok(())
}

#[test]
fn boot_listing_reads_a_validated_backup_without_changing_raw_output() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let list = parse("partition_none,advanced,boot,list,recursive,fullpathname")?;
    let copy = parse("partition_none,advanced,boot,list,filecopy")?;
    let cancel = Cancel::default();
    let mut volume = fat32(SS, 42);
    for table in [48, 49] {
        put32(&mut volume, table * SS + 12, 0x0fff_ffff);
    }
    let root = &mut volume[50 * SS..];
    root[..11].copy_from_slice(b"READ    TXT");
    root[11] = 0x20;
    put16(root, 26, 3);
    put32(root, 28, 4);
    root[SS..SS + 4].copy_from_slice(b"note");
    for intact in [true, false] {
        if !intact {
            volume[..SS].fill(0);
        }
        fs::write(&src, &volume)?;
        let mut names = vec![];
        let r = list.execute(&src, None, 0, 0, &cancel, |event| {
            let Event::Listed(e) = event else { panic!() };
            names.push(e.path);
            Ok(())
        })?;
        assert!(matches!(r, Report::Listed { entries: 1 }));
        assert_eq!(names, ["/READ.TXT"]);
        let dst = temp.path().join(if intact { "primary" } else { "backup" });
        let result = copy.execute(&src, Some(&dst), 1, 4, &cancel, |_| Ok(()))?;
        assert!(matches!(result,Report::Copied(summary) if summary.files==1));
        assert_eq!(fs::read(dst.join("files/READ.TXT"))?, b"note");
        assert_eq!(fs::read(&src)?, volume);
    }
    let raw = temp.path().join("raw.img");
    parse("partition_none,advanced,copy")?.execute(
        &src,
        Some(&raw),
        1,
        volume.len() as u64,
        &cancel,
        |_| Ok(()),
    )?;
    assert_eq!(fs::read(raw)?, volume);
    volume[42 * SS + 510] = 0;
    fs::write(&src, volume)?;
    assert!(
        list.execute(&src, None, 0, 0, &cancel, |_| panic!())
            .is_err()
    );
    refuse("partition_none,advanced,boot,list,filecopy", &exfat(SS))?;
    Ok(())
}

// Give C its own disposable copy. Explicitly avoid discovery of other disks
// and never pass the reference implementation a caller-controlled image.
fn native(script: &str, damaged: &[u8]) -> io::Result<Vec<u8>> {
    let dir = tempfile::tempdir()?;
    let reference = dir.path().join("testdisk.img");
    fs::write(&reference, damaged)?;
    let prompts = !script.ends_with(",noconfirm,write");
    let bin = if prompts {
        std::env::var_os("REFERENCE_REPAIR_BIN")
    } else {
        None
    }
    .or_else(|| std::env::var_os("REFERENCE_BIN"))
    .expect("set REFERENCE_BIN to the absolute directory containing TestDisk");
    let mut child = Command::new(Path::new(&bin).join("testdisk"))
        .env("TERM", "xterm")
        .current_dir(dir.path())
        .args(["/safe", "/log", "/cmd"])
        .arg(&reference)
        .arg(script)
        .stdin(if prompts {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::null())
        .spawn()?;
    // ncurses builds ask for confirmation, then sometimes an acknowledgment.
    if let Some(mut input) = child.stdin.take()
        && let Err(e) = input.write_all(b"Y\nY\nY\n")
        && e.kind() != io::ErrorKind::BrokenPipe
    {
        return Err(e);
    }
    let result = child.wait()?;
    let log = fs::read_to_string(dir.path().join("testdisk.log"))?;
    assert!(
        result.success() && log.contains("TestDisk exited normally"),
        "{script}\n{log}"
    );
    // Pinned thfs.c consumes 9/11 characters from its 10/12-character
    // keywords. C reports the trailing 'p' *after* copying and verifying.
    // Rust accepts only the complete spelling.
    let syntax: Vec<_> = log.lines().filter(|s| s.contains("Syntax error")).collect();
    if script.ends_with("hfsp") {
        assert_eq!(
            syntax,
            ["Syntax error in command line: p"],
            "{script}\n{log}"
        );
        assert!(log.contains("Sectors are identical."), "{script}\n{log}");
    } else {
        assert!(syntax.is_empty(), "{script}\n{log}");
    }
    fs::read(&reference)
}

fn compare_native(script: &str, damaged: &[u8], expected: &[u8]) -> io::Result<()> {
    assert!(native(script, damaged)? == expected, "{script}");
    success(script, damaged, expected)?;
    Ok(())
}

#[test]
#[ignore = "requires REFERENCE_BIN with a noninteractive TestDisk build"]
fn native_testdisk_hfs_headers_match_both_directions() -> io::Result<()> {
    use hfs::{BACKUP, BASE, LEN, PRIMARY};
    for sig in [b"BD".as_slice(), b"H+\0\x04", b"HX\0\x05"] {
        let fixture = hfs::fixture(sig);
        let disk = embedded(&fixture[BASE..BASE + LEN], SS, BASE, 0xaf);
        for (target, token) in [(PRIMARY, "backuphfsp"), (BACKUP, "originalhfsp")] {
            let mut broken = disk.clone();
            broken[target..target + SS].fill(0);
            compare_native(
                &format!("partition_i386,advanced,2,superblock,{token}"),
                &broken,
                &disk,
            )?;
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires REFERENCE_BIN, mkfs.ntfs, mkfs.exfat, and optionally REFERENCE_REPAIR_BIN with ncurses and NTFS-3G, ntfscp and mkfs.fat"]
fn native_testdisk_boot_and_table_copies() -> io::Result<()> {
    // The C copies for FAT32, MFT and the FAT12 fixed root are compiled
    // out without ncurses. Run those cases with a second reference build.
    let interactive = std::env::var_os("REFERENCE_REPAIR_BIN").is_some();
    for (fs, size, tool, args, backup) in [
        (
            "ntfs",
            32 << 20,
            "mkfs.ntfs",
            &["-Q", "-F"][..],
            (32 << 20) - SS,
        ),
        ("exFAT", 32 << 20, "mkfs.exfat", &[], 12 * SS),
        ("fat", 64 << 20, "mkfs.fat", &["-F", "32"], 6 * SS),
        ("fat12", 1440 << 10, "mkfs.fat", &["-F", "12"], 0),
    ] {
        if !interactive && fs.starts_with("fat") {
            continue;
        }
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("volume.img");
        fs::File::create_new(&path)?.set_len(size)?;
        let out = Command::new(tool).args(args).arg(&path).output()?;
        assert!(out.status.success(), "{out:?}");
        if fs == "ntfs" && interactive {
            // The C MFT trials require a root listing with an ordinary file.
            let note = tmp.path().join("note");
            fs::write(&note, b"payload")?;
            let out = Command::new("ntfscp")
                .arg(&path)
                .arg(note)
                .arg("/note")
                .output()?;
            assert!(out.status.success(), "{out:?}");
        }
        let pristine = fs::read(&path)?;
        let mut damaged = pristine.clone();
        let word = |at| u16::from_le_bytes([pristine[at], pristine[at + 1]]) as usize;
        if fs == "fat12" {
            let root = (word(14) + 2 * word(22)) * SS;
            damaged[root..root + SS].fill(0x61);
            compare_native(ROOT, &damaged, &pristine)?;
            continue;
        }
        for (direction, target) in [("backup", 0), ("original", backup)] {
            let script = format!("partition_none,advanced,boot,{direction}{fs}");
            damaged[target..target + SS].fill(0);
            compare_native(&script, &damaged, &pristine)?;
            damaged[target..target + SS].copy_from_slice(&pristine[target..target + SS]);
        }
        if fs == "ntfs" && interactive {
            for field in [48, 56] {
                let lcn = u64::from_le_bytes(pristine[field..field + 8].try_into().unwrap());
                let at = lcn as usize * pristine[13] as usize * SS;
                damaged[at..at + SS].fill(0);
                compare_native(
                    "partition_none,advanced,boot,repairmft",
                    &damaged,
                    &pristine,
                )?;
                damaged[at..at + SS].copy_from_slice(&pristine[at..at + SS]);
            }
        }
        if fs == "fat" {
            put32(&mut damaged, word(14) * SS + 8, 2);
            compare_native(
                "partition_none,advanced,boot,repairfat",
                &damaged,
                &pristine,
            )?;
        }
    }
    Ok(())
}

#[test]
fn rebuild_requires_an_unambiguous_mbr_and_matching_fat_width() -> io::Result<()> {
    let base = 2 * SS;
    let mut volume = fat32(SS, 6);
    for table in [48, 49] {
        put32(&mut volume, table * SS + 12, 4);
        put32(&mut volume, table * SS + 16, 0x0fff_ffff);
    }
    let root = &mut volume[50 * SS..];
    root[..11].copy_from_slice(b"READ    TXT");
    root[11] = 0x20;
    put16(root, 26, 3);
    put32(root, 28, SS + 1);
    volume[..SS].fill(0);
    refuse(REBUILD, &embedded(&volume, SS, base, 0x0c))?; // one backup survives
    volume[6 * SS..7 * SS].fill(0);
    refuse("partition_none,advanced,boot,rebuildbs,write", &volume)?;
    for kind in [1, 6, 7, 0x83] {
        refuse(REBUILD_NO_CONFIRM, &embedded(&volume, SS, base, kind))?;
    }
    let mut disk = embedded(&volume, SS, base, 0x0c);
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let dst = tmp.path().join("result");
    fs::write(&src, &disk)?;
    let r = run(REBUILD, &src, &dst, disk.len() as u64)?;
    assert!(r.detail.contains("FAT32"));
    let mut restored = fs::read(&dst)?;
    assert_eq!(restored[base + 13], 1);
    assert_eq!(restored[base + 44], 2);
    assert_eq!(
        restored[base..base + SS],
        restored[base + 6 * SS..base + 7 * SS]
    );
    restored[base..base + SS].fill(0);
    restored[base + 6 * SS..base + 7 * SS].fill(0);
    assert!(restored == disk);
    assert!(fs::read(&src)? == disk);
    disk[450] = 0x83;
    put32(&mut disk, 454, 2);
    put32(&mut disk, 458, 1);
    refuse(REBUILD, &disk)?; // overlapping slot
    disk[450] = 0;
    disk[base + 48 * SS + 12] ^= 1;
    refuse(REBUILD, &disk)
}

#[test]
fn rebuild_ntfs_checks_mirror_and_stays_within_the_selected_volume() -> io::Result<()> {
    use ntfs::{BASE, CLUSTERS, MIRROR};
    let last = BASE + CLUSTERS * SS;
    let fixture = ntfs::fixture(SS);
    let mut disk = embedded(&fixture[BASE..last + SS], SS, BASE, 7);
    refuse(REBUILD, &disk)?;
    disk[BASE..BASE + SS].fill(0);
    refuse(REBUILD, &disk)?;
    disk[last..last + SS].fill(0);
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let dst = tmp.path().join("copy");
    fs::write(&src, &disk)?;
    let c = Cancel::default();
    let bytes = disk.len() as u64;
    let cmd = parse(REBUILD_NO_CONFIRM)?;
    assert!(cmd.execute(&src, None, 1, bytes, &c, |_| Ok(())).is_err());
    assert!(
        cmd.execute(&src, Some(&dst), 1, bytes - 1, &c, |_| Ok(()))
            .is_err()
    );
    assert!(!dst.exists());
    let r = run(REBUILD_NO_CONFIRM, &src, &dst, bytes)?;
    assert!(r.detail.contains("NTFS"));
    let mut restored = fs::read(&dst)?;
    assert_eq!(restored[BASE..BASE + SS], restored[last..last + SS]);
    assert_eq!(&restored[BASE + 3..BASE + 11], b"NTFS    ");
    restored[BASE..BASE + SS].fill(0);
    restored[last..last + SS].fill(0);
    assert!(restored == disk);
    assert!(fs::read(&src)? == disk);
    disk[BASE + MIRROR * SS + 510] ^= 1;
    refuse(REBUILD_NO_CONFIRM, &disk)
}

#[test]
#[ignore = "requires REFERENCE_BIN, mkfs.ntfs, ntfscp, mkfs.fat, mmd and mcopy"]
fn native_rebuild_geometry_matches_and_new_copy_restores_access() -> io::Result<()> {
    const BASE: usize = 1 << 20;
    for (size, tool, args, kind) in [
        (1440 << 10, "mkfs.fat", &["-F", "12"][..], 1),
        (32 << 20, "mkfs.fat", &["-F", "16"], 6),
        (64 << 20, "mkfs.fat", &["-F", "32"], 0x0c),
        (32 << 20, "mkfs.ntfs", &["-F", "-Q"], 7),
    ] {
        let d = tempfile::tempdir()?;
        let volume = d.path().join("volume");
        let src = d.path().join("source");
        let dst = d.path().join("copy");
        fs::File::create_new(&volume)?.set_len(size)?;
        let out = Command::new(tool).args(args).arg(&volume).output()?;
        assert!(out.status.success(), "{out:?}");
        let note = d.path().join("note");
        let payload = b"hello".repeat(5000);
        fs::write(&note, &payload)?;
        if kind == 7 {
            let out = Command::new("ntfscp")
                .arg(&volume)
                .arg(&note)
                .arg("/NOTE.TXT")
                .output()?;
            assert!(out.status.success(), "{out:?}");
        } else {
            // fat_adv.c needs at least three corroborating child directories
            // to choose a FAT32 root cluster without an interactive prompt.
            let out = Command::new("mmd")
                .arg("-i")
                .arg(&volume)
                .args(["::FIRST", "::SECOND", "::EMPTY", "::SECOND/THIRD"])
                .output()?;
            assert!(out.status.success(), "{out:?}");
            let out = Command::new("mcopy")
                .arg("-i")
                .arg(&volume)
                .arg(&note)
                .arg("::SECOND/THIRD/NOTE.TXT")
                .output()?;
            assert!(out.status.success(), "{out:?}");
        }
        let mut disk = embedded(&fs::read(&volume)?, SS, BASE, kind);
        let old = disk[BASE..BASE + SS].to_vec();
        let other = match kind {
            7 => Some(BASE + size as usize - SS),
            0x0c => Some(BASE + 6 * SS),
            _ => None,
        };
        disk[BASE..BASE + SS].fill(0);
        if let Some(at) = other {
            disk[at..at + SS].fill(0);
        }
        fs::write(&src, &disk)?;
        run(REBUILD_NO_CONFIRM, &src, &dst, disk.len() as u64)?;
        assert!(fs::read(&src)? == disk);
        let mut rust = fs::read(&dst)?;
        let upstream = native(REBUILD_NO_CONFIRM, &disk)?;
        let c = &upstream[BASE..BASE + SS];
        let new = &rust[BASE..BASE + SS];
        // The programs deliberately use different OEM, CHS, serial and
        // executable bytes. Compare the fields that place the filesystem.
        for range in [11..24, 28..36, 510..512] {
            assert_eq!(new[range.clone()], c[range], "MBR type {kind:#x}");
        }
        match kind {
            7 => {
                assert_eq!(new[40..72], c[40..72]);
                assert_eq!(new[40..72], old[40..72]);
                assert_eq!(
                    rescue::ntfs::check_mft(&dst, BASE as u64, &Cancel::default())?.status,
                    MftStatus::Matching
                );
            }
            0x0c => {
                assert_eq!(new[36..52], c[36..52]);
                assert_eq!(new[36..52], old[36..52]);
            }
            _ => assert_eq!(new[11..24], old[11..24]),
        }
        let cancel = Cancel::default();
        let mut id = None;
        rescue::filesystem::list(&dst, BASE as u64, &cancel, |entry| {
            if entry.path.ends_with("/NOTE.TXT") && entry.recoverable {
                id = Some(entry.id);
            }
        })?;
        let recovered = d.path().join("recovered");
        rescue::filesystem::recover(&dst, BASE as u64, id.unwrap(), &recovered, &cancel)?;
        assert_eq!(fs::read(recovered)?, payload);
        if let Some(at) = other {
            assert_eq!(rust[BASE..BASE + SS], rust[at..at + SS]);
            rust[at..at + SS].fill(0);
        }
        rust[BASE..BASE + SS].fill(0);
        assert!(rust == disk);
    }
    Ok(())
}

#[test]
fn repairs_require_consistent_partition_boundaries() -> io::Result<()> {
    let mut volume = fat32(SS, 6);
    volume[..SS].fill(0);
    let mut mbr = embedded(&volume, SS, 64 * SS, 0x0c);
    mbr[450] = 0x0c;
    put32(&mut mbr, 454, 63);
    put32(&mut mbr, 458, 64);
    refuse("partition_i386,advanced,2,boot,backupfat", &mbr)?;

    // Two independently plausible copies of the same filesystem. The GPT
    // headers and array checksums are correct but slot 1 points to different
    // locations. A scripted writer must not pick one.
    let dir = tempfile::tempdir()?;
    let image = dir.path().join("disk");
    let mut bytes = vec![0; 512 * SS];
    for start in [64, 256] {
        bytes[start * SS..start * SS + volume.len()].copy_from_slice(&volume);
    }
    fs::write(&image, &bytes)?;
    let mut tables = Vec::new();
    for lba in [64, 256] {
        let path = dir.path().join(lba.to_string());
        rescue::disk::rebuild_with_backups(
            &image,
            &path,
            512,
            rescue::disk::Table::Gpt,
            &[rescue::disk::MbrPartition {
                offset: lba * 512,
                ..Default::default()
            }],
            &[(lba + 6) * 512],
            &Cancel::default(),
        )?;
        tables.push(fs::read(&path)?);
    }
    let script = "partition_gpt,advanced,1,boot,backupfat";
    let mut damaged = tables[0].clone();
    damaged[479 * SS..].copy_from_slice(&tables[1][479 * SS..]);
    refuse(script, &damaged)?;
    for pos in [SS, 511 * SS] {
        let mut single = tables[0].clone();
        single[pos] ^= 1;
        let mut expected = single.clone();
        expected[64 * SS..65 * SS].copy_from_slice(&volume[6 * SS..7 * SS]);
        success(script, &single, &expected)?;
    }
    Ok(())
}
