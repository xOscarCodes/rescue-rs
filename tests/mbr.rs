use rescue::{
    Cancel,
    disk::{MbrPartition, Table, inspect, rebuild, rebuild_mbr},
};
use std::{fs, io, process::Command};

fn choice(at: usize, ss: usize, logical: bool) -> MbrPartition {
    MbrPartition {
        offset: (at * ss) as u64,
        logical,
        ..Default::default()
    }
}

fn entry(bytes: &[u8], pos: usize) -> (u8, u8, u32, u32) {
    let e = &bytes[pos..pos + 16];
    (
        e[0],
        e[4],
        u32::from_le_bytes(e[8..12].try_into().unwrap()),
        u32::from_le_bytes(e[12..].try_into().unwrap()),
    )
}

fn disk(ss: usize, starts: &[usize]) -> Vec<u8> {
    let sectors = starts.iter().max().unwrap() + 48;
    let mut bytes = vec![0; ss * sectors];
    bytes[..446].fill(0x9c);
    bytes[512..ss].fill(0x77);
    for &at in starts {
        let b = &mut bytes[at * ss..][..32 * ss];
        b[3..11].copy_from_slice(b"NTFS    ");
        b[11..13].copy_from_slice(&(ss as u16).to_le_bytes());
        b[13] = 1;
        b[40..48].copy_from_slice(&31u64.to_le_bytes());
        b[48..56].copy_from_slice(&4u64.to_le_bytes());
        b[510..512].copy_from_slice(&[0x55, 0xaa]);
        b[ss..].fill(0xb2);
    }
    bytes
}

#[test]
fn explicit_primaries_and_three_links_restore_only_table_bytes() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let cancel = Cancel::default();
    let starts = [8, 64, 120, 200, 274, 335];
    for ss in [512, 1024, 2048, 4096] {
        let mut bytes = disk(ss, &starts);
        // A surviving EBR can contain executable code and extra sector data.
        let old = &mut bytes[119 * ss..120 * ss];
        old[..446].fill(0xce);
        old[450] = 7;
        old[454] = 1;
        old[458] = 32;
        old[510..512].copy_from_slice(&[0x55, 0xaa]);
        old[512..].fill(0xd3);
        let src = tmp.path().join(format!("{ss}.img"));
        let dst = src.with_extension("new");
        fs::write(&src, &bytes)?;
        let mut list = starts.map(|at| choice(at, ss, (120..=274).contains(&at)));
        list[1].active = true;
        list[1].kind = Some(0x17);
        list[3].kind = Some(0x87);
        list.reverse();
        rebuild_mbr(&src, &dst, ss as u32, &list, &cancel)?;
        assert!(fs::read(&src)? == bytes);
        let out = fs::read(&dst)?;
        assert_eq!(entry(&out, 446), (0, 7, 8, 32));
        assert_eq!(entry(&out, 462), (128, 0x17, 64, 32));
        assert_eq!(entry(&out, 478), (0, 15, 119, 187));
        assert_eq!(entry(&out, 494), (0, 7, 335, 32));
        let links = [(119, 7, 80), (199, 0x87, 154), (273, 7, 0)];
        for (at, kind, next) in links {
            let pos = at * ss + 446;
            assert_eq!(entry(&out, pos), (0, kind, 1, 32));
            if next != 0 {
                assert_eq!(entry(&out, pos + 16), (0, 5, next, 33));
            } else {
                assert_eq!(entry(&out, pos + 16), (0, 0, 0, 0));
            }
            assert_eq!(&out[pos + 32..pos + 64], &[0; 32]);
        }
        for at in [0, 119, 199, 273] {
            let pos = at * ss;
            assert_eq!(&out[pos + 510..pos + 512], &[0x55, 0xaa]);
            bytes[pos + 446..pos + 512].copy_from_slice(&out[pos + 446..pos + 512]);
        }
        assert!(bytes == out);
        let layout = inspect(&dst, ss as u32, false, &cancel)?;
        assert!(layout.warnings.is_empty());
        assert_eq!(layout.partitions.len(), starts.len());
        for (p, expected) in layout.partitions.iter().zip(list.iter().rev()) {
            assert_eq!(p.offset, expected.offset);
            assert_eq!(p.size, 32 * ss as u64);
            assert_eq!(p.kind, format!("0x{:02x}", expected.kind.unwrap_or(7)));
            assert_eq!(p.source, if expected.logical { "EBR" } else { "MBR" });
        }
        let again = src.with_extension("again");
        rebuild_mbr(&dst, &again, ss as u32, &list, &cancel)?;
        assert!(fs::read(&again)? == out);
    }
    Ok(())
}

#[test]
fn single_logical_partition_and_primary_default_compatibility() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let cancel = Cancel::default();
    let src = tmp.path().join("disk");
    fs::write(&src, disk(512, &[2]))?;
    let dst = tmp.path().join("extended");
    rebuild_mbr(&src, &dst, 512, &[choice(2, 512, true)], &cancel)?;
    let b = fs::read(dst)?;
    assert_eq!(entry(&b, 446), (0, 15, 1, 33));
    assert_eq!(entry(&b, 512 + 446), (0, 7, 1, 32));
    assert_eq!(entry(&b, 512 + 462), (0, 0, 0, 0));
    let plain = tmp.path().join("plain");
    let explicit = tmp.path().join("explicit");
    rebuild(&src, &plain, 512, Table::Mbr, &[1024], &cancel)?;
    rebuild_mbr(&src, &explicit, 512, &[choice(2, 512, false)], &cancel)?;
    assert!(fs::read(plain)? == fs::read(explicit)?);
    Ok(())
}

#[test]
fn rejects_collisions_overlaps_unknown_ebr_data_and_invalid_expert_settings() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let cancel = Cancel::default();
    let src = tmp.path().join("disk");
    let dst = tmp.path().join("copy");
    let original = disk(512, &[1, 33, 67, 102, 137, 172]);
    fs::write(&src, &original)?;
    let p = |at| choice(at, 512, false);
    let l = |at| choice(at, 512, true);
    let active = |v| MbrPartition { active: true, ..v };
    let refused = |spec: &[MbrPartition]| {
        assert!(
            rebuild_mbr(&src, &dst, 512, spec, &cancel).is_err(),
            "{spec:?}"
        );
        assert!(!dst.exists());
    };
    for kind in [0, 5, 15, 0x85, 0xee] {
        refused(&[MbrPartition {
            kind: Some(kind),
            ..p(1)
        }]);
    }
    for list in [
        vec![],
        vec![l(1)],
        vec![p(1), l(33)],
        vec![l(67), l(67)],
        vec![active(l(67))],
        vec![active(p(1)), active(p(33))],
        vec![l(67), p(102), l(137)],
        vec![p(1), p(33), p(67), p(102), l(137)],
        vec![p(1), p(33), p(67), p(102), p(137)],
        vec![p(1), p(19)],
        vec![l(99)],
        vec![l(100000)],
        vec![MbrPartition {
            offset: u64::MAX,
            ..Default::default()
        }],
    ] {
        refused(&list);
    }
    // Do not silently promote the fifth primary to a logical partition.
    assert!(
        rebuild(
            &src,
            &dst,
            512,
            Table::Mbr,
            &[512, 33 * 512, 67 * 512, 102 * 512, 137 * 512],
            &cancel
        )
        .is_err()
    );
    for at in [0, 446, 458, 510] {
        let mut occupied = original.clone();
        occupied[66 * 512 + at] = 0xca;
        fs::write(&src, &occupied)?;
        refused(&[l(67)]);
        assert!(fs::read(&src)? == occupied);
    }
    // The sector is zeroed but a surviving primary still claims it.
    let mut claimed = original.clone();
    claimed[450] = 0x83;
    claimed[454] = 64;
    claimed[458] = 3;
    claimed[510..512].copy_from_slice(&[0x55, 0xaa]);
    fs::write(&src, &claimed)?;
    refused(&[l(67)]);
    fs::write(&src, &original)?;
    assert!(rebuild_mbr(&src, &src, 512, &[l(67)], &cancel).is_err());
    fs::write(&dst, b"keep")?;
    assert!(rebuild_mbr(&src, &dst, 512, &[l(67)], &cancel).is_err());
    assert_eq!(fs::read(&dst)?, b"keep");
    cancel.cancel();
    assert!(rebuild_mbr(&src, &tmp.path().join("cancel"), 512, &[l(67)], &cancel).is_err());
    assert!(fs::read(&src)? == original);
    assert_eq!(fs::read_dir(tmp.path())?.count(), 2);
    Ok(())
}

fn native_image(tmp: &tempfile::TempDir) -> io::Result<std::path::PathBuf> {
    let src = tmp.path().join("raw.img");
    let dst = tmp.path().join("restored.img");
    let starts = [2048, 8192, 14336, 20480, 26624];
    let mut disk = vec![0; 32768 * 512];
    for start in starts {
        let path = tmp.path().join(format!("fat-{start}"));
        assert!(
            Command::new("mkfs.fat")
                .args(["-F", "12", "-C", "-h", &start.to_string()])
                .arg(&path)
                .arg("2048")
                .output()?
                .status
                .success()
        );
        let data = fs::read(&path)?;
        disk[start * 512..start * 512 + data.len()].copy_from_slice(&data);
    }
    fs::write(&src, &disk)?;
    let mut list = starts.map(|i| choice(i, 512, i >= 14336));
    list[0].active = true;
    list[1].kind = Some(0x11);
    rebuild_mbr(&src, &dst, 512, &list, &Cancel::default())?;
    assert!(fs::read(src)? == disk);
    Ok(dst)
}

#[test]
#[ignore = "requires sfdisk and mkfs.fat on PATH"]
fn native_sfdisk_reads_chain_and_active_flag() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dst = native_image(&tmp)?;
    let result = Command::new("sfdisk").arg("--json").arg(&dst).output()?;
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&result.stdout)?;
    let table = &json["partitiontable"];
    assert_eq!(table["label"], "dos");
    let partitions = table["partitions"].as_array().unwrap();
    assert_eq!(partitions.len(), 6, "{table}");
    for (i, (start, kind)) in [
        (2048, "1"),
        (8192, "11"),
        (14335, "f"),
        (14336, "1"),
        (20480, "1"),
        (26624, "1"),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(partitions[i]["start"], start, "{table}");
        assert_eq!(
            partitions[i]["size"],
            if i == 2 { 16385 } else { 4096 },
            "{table}"
        );
        assert_eq!(partitions[i]["type"], kind, "{table}");
        assert_eq!(partitions[i]["bootable"].as_bool().unwrap_or(false), i == 0);
    }
    assert!(
        Command::new("sfdisk")
            .arg("--verify")
            .arg(&dst)
            .output()?
            .status
            .success()
    );
    Ok(())
}

#[test]
#[ignore = "requires testdisk and mkfs.fat on PATH"]
fn native_testdisk_lists_logical_volumes() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dst = native_image(&tmp)?;
    let output = Command::new("testdisk")
        .current_dir(tmp.path())
        .arg("/list")
        .arg(&dst)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    for prefix in [
        "1 * FAT12",
        "2 P hid. FAT12",
        "3 E extended LBA",
        "5 L FAT12",
        "6 L FAT12",
        "7 L FAT12",
    ] {
        assert!(
            text.lines().any(|l| l.trim_start().starts_with(prefix)),
            "{text}"
        );
    }
    assert_eq!(
        text.lines()
            .filter(|l| l.trim_start().starts_with("X extended"))
            .count(),
        2
    );
    Ok(())
}

#[test]
#[ignore = "requires sfdisk with --sector-size support on PATH"]
fn native_sfdisk_4k() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let starts = [128, 256, 384];
    let src = tmp.path().join("raw.img");
    let dst = tmp.path().join("output.img");
    fs::write(&src, disk(4096, &starts))?;
    let list = starts.map(|i| choice(i, 4096, i >= 256));
    rebuild_mbr(&src, &dst, 4096, &list, &Cancel::default())?;
    let output = Command::new("sfdisk")
        .args(["--sector-size", "4096", "--json"])
        .arg(&dst)
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    let table = &json["partitiontable"];
    assert_eq!(table["sectorsize"], 4096);
    let partitions = table["partitions"].as_array().unwrap();
    assert_eq!(partitions.len(), 4);
    for (p, start) in partitions.iter().zip([128, 255, 256, 384]) {
        assert_eq!(p["start"], start);
        assert_eq!(p["size"], if start == 255 { 161 } else { 32 });
        assert_eq!(p["type"], if start == 255 { "f" } else { "7" });
    }
    Ok(())
}

#[test]
fn writer_and_reader_agree_on_ebr_chain_limit() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let dst = tmp.path().join("copy");
    let cancel = Cancel::default();
    let starts = (0..513).map(|n| 2 + n * 33).collect::<Vec<_>>();
    fs::write(&src, disk(512, &starts))?;
    let list = starts
        .iter()
        .map(|&i| choice(i, 512, true))
        .collect::<Vec<_>>();
    assert!(rebuild_mbr(&src, &dst, 512, &list, &cancel).is_err());
    assert!(!dst.exists());
    rebuild_mbr(&src, &dst, 512, &list[..512], &cancel)?;
    let result = inspect(&dst, 512, false, &cancel)?;
    assert!(result.warnings.is_empty());
    assert_eq!(result.partitions.len(), 512);
    assert_eq!(result.partitions[511].offset, list[511].offset);
    Ok(())
}
