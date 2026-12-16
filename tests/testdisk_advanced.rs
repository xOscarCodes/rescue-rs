//! Non-interactive TestDisk advanced commands. All images are disposable fixtures.
use rescue::{
    Cancel,
    testdisk_cmd::{Event, Report, parse},
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Seek, SeekFrom, Write},
    path::Path,
    process::Command,
};

const BASE: usize = 1 << 20;
const COPY: &str = "partition_i386,advanced,2,copy";
const SEARCH: &str = "partition_i386,advanced,2,superblock";

#[cfg(feature = "cli")]
#[test]
fn positional_copy_requires_explicit_output_and_keeps_the_final_partial_sector() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let disk = [0x5a; 4097];
    fs::write(temp.path().join("disk.img"), disk)?;
    let script = "partition_none,advanced,255,copy";
    let run = |options: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rescue"))
            .current_dir(temp.path())
            .args(["--quiet", "--json"])
            .args(options)
            .args(["/cmd", "disk.img", script])
            .output()
    };
    assert!(!run(&[])?.status.success());
    assert_eq!(fs::read_dir(temp.path())?.count(), 1);
    let result = run(&["/d", "partition.dd"])?;
    assert!(result.status.success(), "{result:?}");
    let summary: serde_json::Value = serde_json::from_slice(&result.stdout)?;
    assert_eq!(summary["event"], "summary");
    assert_eq!(summary["data"]["bytes"], disk.len());
    assert_eq!(fs::read(temp.path().join("partition.dd"))?, disk);
    Ok(())
}

fn mbr(size: usize, ss: usize) -> Vec<u8> {
    let mut header = vec![0; BASE];
    header[510..512].copy_from_slice(&[0x55, 0xaa]);
    header[466] = 0x83;
    header[470..474].copy_from_slice(&((BASE / ss) as u32).to_le_bytes());
    header[474..478].copy_from_slice(&((size / ss) as u32).to_le_bytes());
    header
}

#[test]
fn copy_includes_every_byte_of_an_unrecognized_slot_and_no_neighbors() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("disk.img");
    let volume: Vec<_> = (0..65 * 4096).map(|i| (i % 251) as u8).collect();
    let limit = volume.len() as u64;
    for ss in [512, 4096] {
        let mut disk = mbr(volume.len(), ss);
        disk.extend_from_slice(&volume);
        disk.extend_from_slice(&[0xed; 4096]);
        fs::write(&src, &disk)?;
        let dst = temp.path().join(format!("part-{ss}"));
        let copy = parse(&format!("partition_i386,geometry,N,{ss},advanced,2,copy"))?;
        assert!(copy.needs_output());
        let mut progress = vec![];
        let result = copy.execute(&src, Some(&dst), 1, limit, &Cancel::default(), |event| {
            let Event::Progress { bytes, total } = event else {
                panic!()
            };
            assert_eq!(total, limit);
            progress.push(bytes);
            Ok(())
        })?;
        assert_eq!(progress, [131072, 262144, limit]);
        let Report::Imaged(report) = result else {
            panic!()
        };
        assert_eq!(report.offset, BASE as u64);
        assert_eq!(report.bytes, limit);
        assert_eq!(report.sha256, format!("{:x}", Sha256::digest(&volume)));
        for existing in [&src, &dst] {
            let c = Cancel::default();
            assert!(
                copy.execute(&src, Some(existing), 1, limit, &c, |_| Ok(()))
                    .is_err()
            );
        }
        assert_eq!(fs::read(&src)?, disk);
        assert_eq!(fs::read(&dst)?, volume);
    }
    Ok(())
}

#[test]
fn protective_mbr_slot_cannot_be_copied_as_data() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("disk.img");
    let dst = temp.path().join("part.img");
    let mut disk = mbr(8192, 512);
    disk[466] = 0xee;
    disk.resize(BASE + 8192, 0);
    fs::write(&src, disk)?;
    for script in [COPY, "partition_i386,advanced,copy"] {
        let result =
            parse(script)?.execute(&src, Some(&dst), 1, 8192, &Cancel::default(), |_| panic!());
        assert!(result.is_err());
        assert!(!dst.exists());
    }
    Ok(())
}

#[test]
fn single_file_exports_enforce_limits_and_stage_until_final_checks() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("disk.img");
    let dst = temp.path().join("out");
    let size = 256 << 10;
    let mut disk = mbr(size, 512);
    disk.resize(BASE + size, 42);
    fs::write(&src, &disk)?;
    let c = Cancel::default();
    for script in [COPY, "partition_i386,analyse,backup"] {
        let cmd = parse(script)?;
        for (path, files, bytes) in [
            (None, 1, u64::MAX),
            (Some(dst.as_path()), 0, u64::MAX),
            (Some(dst.as_path()), 1, 1),
        ] {
            assert!(
                cmd.execute(&src, path, files, bytes, &c, |_| panic!())
                    .is_err()
            );
            assert!(!dst.exists());
        }
    }
    for script in [
        "partition_i386,advanced,1,copy",
        SEARCH,
        "partition_none,advanced,boot",
    ] {
        assert!(
            parse(script)?
                .execute(&src, Some(&dst), 1, u64::MAX, &c, |_| panic!())
                .is_err()
        );
    }
    let copy = parse(COPY)?;
    for mode in ["visitor", "cancel", "source", "destination"] {
        let c = Cancel::default();
        let result = copy.execute(&src, Some(&dst), 1, size as u64, &c, |event| {
            if let Event::Progress { bytes, total } = event
                && bytes == total
            {
                assert!(!dst.exists());
                match mode {
                    "visitor" => return Err(io::Error::other("consumer closed")),
                    "cancel" => c.cancel(),
                    "source" => fs::OpenOptions::new()
                        .append(true)
                        .open(&src)?
                        .write_all(&[1])?,
                    _ => fs::write(&dst, b"occupied")?,
                }
            }
            Ok(())
        });
        assert!(result.is_err(), "{mode}");
        if mode == "destination" {
            assert_eq!(fs::read(&dst)?, b"occupied");
        } else {
            assert_eq!(fs::read_dir(temp.path())?.count(), 1);
        }
    }
    Ok(())
}

fn hits(src: &Path) -> io::Result<Vec<(u64, u64, u64)>> {
    let mut hits = vec![];
    let result = parse(SEARCH)?.execute(src, None, 0, 0, &Cancel::default(), |event| {
        let Event::Superblock(hit) = event else {
            panic!()
        };
        let s = hit.record;
        assert_eq!(s.offset, BASE as u64 + hit.sector * 512);
        hits.push((hit.sector, s.block, s.block_size));
        Ok(())
    })?;
    assert!(matches!(result, Report::Superblocks { found } if found == hits.len() as u64));
    Ok(hits)
}

#[test]
fn superblock_search_recovers_backups_and_respects_slot_length() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("disk.img");
    // The primary is erased. Each sparse copy must independently validate.
    let groups = 6;
    let blocks = 1 + groups * 8192;
    let size = blocks * 1024;
    let mut out = fs::File::create(&src)?;
    out.set_len((BASE + size) as u64)?;
    out.write_all(&mbr(size, 512))?;
    for group in [1, 3, 5] {
        let mut sb = [0; 1024];
        for (offset, n) in [
            (0, groups * 16),
            (4, blocks),
            (20, 1),
            (32, 8192),
            (36, 8192),
            (40, 16),
            (56, 0xef53),
            (76, 1),
            (88, 128),
            (90, group),
            (100, 1),
        ] {
            sb[offset..offset + 2].copy_from_slice(&(n as u16).to_le_bytes());
        }
        if group == 3 {
            sb[90] = 1; // a valid-looking copy in the wrong group
        }
        out.seek(SeekFrom::Start((BASE + (1 + group * 8192) * 1024) as u64))?;
        out.write_all(&sb)?;
    }
    assert_eq!(hits(&src)?, [(16386, 8193, 1024), (81922, 40961, 1024)]);
    out.rewind()?;
    out.write_all(&mbr(size - 512, 512))?;
    assert!(hits(&src)?.is_empty());
    Ok(())
}

#[test]
fn hfs_superblock_dump_detects_a_surviving_alternate() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("hfs.img");
    let mut volume = [0; 8192];
    let last = volume.len() - 1024;
    let h = &mut volume[last..];
    h[..4].copy_from_slice(b"H+\0\x04");
    h[40..44].copy_from_slice(&4096u32.to_be_bytes());
    h[44..48].copy_from_slice(&2u32.to_be_bytes());
    fs::write(&src, volume)?;
    let mut offsets = vec![];
    let result = parse("partition_none,advanced,255,superblock,dump")?.execute(
        &src,
        None,
        0,
        0,
        &Cancel::default(),
        |event| {
            let Event::Dump { offset, .. } = event else {
                panic!()
            };
            offsets.push(offset);
            Ok(())
        },
    )?;
    assert_eq!(offsets, [1024, last as u64]);
    let Report::Headers(report) = result else {
        panic!()
    };
    assert_eq!(report.filesystem, "HFS+");
    assert!(!report.primary.valid);
    assert!(report.backup.unwrap().valid);
    assert_eq!(report.identical, Some(false));
    assert_eq!(fs::read(&src)?, volume);
    Ok(())
}

fn native(image: &Path, script: &str) -> io::Result<String> {
    let output = tempfile::tempdir()?;
    let reference =
        std::env::var_os("REFERENCE_BIN").expect("set REFERENCE_BIN to the upstream src directory");
    let result = Command::new(Path::new(&reference).join("testdisk"))
        .current_dir(output.path())
        .args(["/safe", "/log", "/cmd"])
        .arg(image)
        .arg(script)
        .output()?;
    let log = fs::read_to_string(output.path().join("testdisk.log"))?;
    assert!(
        result.status.success() && log.contains("TestDisk exited normally"),
        "{script}\n{log}"
    );
    if script == COPY {
        let dst = output.path().join("rust.dd");
        parse(COPY)?.execute(image, Some(&dst), 1, u64::MAX, &Cancel::default(), |_| {
            Ok(())
        })?;
        assert!(fs::read(dst)? == fs::read(output.path().join("image.dd"))?);
    }
    Ok(log)
}

#[test]
#[ignore = "requires REFERENCE_BIN with non-interactive TestDisk and mkfs.ext2/3/4"]
fn native_testdisk_ext_search_and_partition_bytes() -> io::Result<()> {
    for (fs, bs, size_mib) in [("ext4", 1024, 32), ("ext3", 2048, 128), ("ext2", 4096, 512)] {
        let temp = tempfile::tempdir()?;
        let src = temp.path().join("disk.img");
        let size = size_mib << 20;
        let mut disk = fs::File::create(&src)?;
        disk.set_len((BASE + size + 8192) as u64)?;
        disk.write_all(&mbr(size, 512))?;
        let format = Command::new(format!("mkfs.{fs}"))
            .args(["-q", "-F", "-b"])
            .arg(bs.to_string())
            .args(["-E", "offset=1048576"])
            .arg(&src)
            .arg((size / bs).to_string())
            .output()?;
        assert!(format.status.success(), "{format:?}");
        if fs == "ext4" {
            native(&src, COPY)?;
        }
        for count in [3, 2] {
            if count == 2 {
                disk.seek(SeekFrom::Start((BASE + 1024) as u64))?;
                disk.write_all(&[0; 1024])?;
            }
            let log = native(&src, SEARCH)?;
            let rows: Vec<_> = log
                .lines()
                .filter(|line| line.starts_with("Ext2 superblock found at sector "))
                .collect();
            let rust = hits(&src)?;
            assert_eq!(rows.len(), count, "{log}");
            assert_eq!(rust.len(), count);
            for ((sector, block, size), row) in rust.into_iter().zip(rows) {
                assert_eq!(
                    row,
                    format!(
                        "Ext2 superblock found at sector {sector} (block={block}, blocksize={size})"
                    )
                );
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires REFERENCE_BIN with non-interactive TestDisk and mkfs.fat, mkfs.ntfs, mkfs.exfat"]
fn native_testdisk_boot_status_matches_before_and_after_backup_damage() -> io::Result<()> {
    let script = "partition_none,advanced,boot";
    for (name, length, command, options, backup) in [
        ("FAT12", 1440 << 10, "mkfs.fat", &["-F", "12"][..], None),
        ("FAT16", 32 << 20, "mkfs.fat", &["-F", "16"], None),
        ("FAT32", 64 << 20, "mkfs.fat", &["-F", "32"], Some(3072)),
        ("exFAT", 32 << 20, "mkfs.exfat", &[], Some(6144)),
        (
            "NTFS",
            32 << 20,
            "mkfs.ntfs",
            &["-F", "-Q"],
            Some((32 << 20) - 512),
        ),
    ] {
        let temp = tempfile::tempdir()?;
        let src = temp.path().join("volume.img");
        let mut disk = fs::File::create(&src)?;
        disk.set_len(length)?;
        let format = Command::new(command).args(options).arg(&src).output()?;
        assert!(format.status.success(), "{format:?}");
        for intact in [true, false] {
            if !intact {
                let Some(offset) = backup else { break };
                disk.seek(SeekFrom::Start(offset))?;
                disk.write_all(&[0; 512])?;
            }
            let log = native(&src, script)?;
            let status: Vec<_> = log
                .lines()
                .filter_map(|line| match line {
                    "OK" | "exFAT OK" | "Status: OK" => Some(true),
                    "Bad" | "Status: Bad" => Some(false),
                    _ => None,
                })
                .collect();
            let result =
                parse(script)?.execute(&src, None, 0, 0, &Cancel::default(), |_| Ok(()))?;
            let Report::Headers(rust) = result else {
                panic!()
            };
            assert_eq!(rust.filesystem, name);
            assert_eq!(rust.backup.as_ref().map(|h| h.offset), backup);
            assert_eq!(status.first(), Some(&true), "{log}");
            assert_eq!(status.len(), 1 + usize::from(backup.is_some()), "{log}");
            assert_eq!(status[0], rust.primary.valid);
            assert_eq!(status.get(1).copied(), rust.backup.map(|h| h.valid));
            assert_eq!(rust.identical, backup.map(|_| intact));
            assert_eq!(
                log.contains("Sectors are identical."),
                rust.identical == Some(true),
                "{log}"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires REFERENCE_BIN with non-interactive TestDisk"]
fn native_testdisk_hfs_header_status() -> io::Result<()> {
    let script = "partition_none,advanced,superblock";
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("hfs.img");
    for name in ["HFS", "HFS+", "HFSX"] {
        let mut volume = [0; 8192];
        let h = &mut volume[1024..1536];
        if name == "HFS" {
            h[..2].copy_from_slice(b"BD");
            h[18..20].copy_from_slice(&10u16.to_be_bytes());
            h[20..24].copy_from_slice(&512u32.to_be_bytes());
            h[28..30].copy_from_slice(&4u16.to_be_bytes());
        } else {
            h[..4].copy_from_slice(if name == "HFS+" {
                b"H+\0\x04"
            } else {
                b"HX\0\x05"
            });
            h[40..44].copy_from_slice(&4096u32.to_be_bytes());
            h[44..48].copy_from_slice(&2u32.to_be_bytes());
        }
        for intact in [false, true] {
            if intact {
                volume.copy_within(1024..1536, 7168);
            }
            fs::write(&src, volume)?;
            let log = native(&src, script)?;
            let result =
                parse(script)?.execute(&src, None, 0, 0, &Cancel::default(), |_| Ok(()))?;
            let Report::Headers(rust) = result else {
                panic!()
            };
            assert_eq!(rust.filesystem, name);
            assert!(rust.primary.valid);
            assert_eq!(rust.backup.unwrap().valid, intact);
            assert_eq!(rust.identical, Some(intact));
            let valid = log
                .lines()
                .filter(|line| matches!(*line, "HFS Ok" | "HFS+ OK"))
                .count();
            assert_eq!(valid, 1 + usize::from(intact), "{log}");
            assert_eq!(log.contains("Sectors are identical."), intact, "{log}");
        }
    }
    Ok(())
}
