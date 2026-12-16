use super::*;
use std::fs;

fn request(tool: Tool, save: bool, start: usize, length: usize) -> Request {
    Request {
        partition: None,
        tool,
        save,
        offset: start.to_string(),
        length: length.to_string(),
        sector: 512,
    }
}

#[test]
fn byte_fields_are_exact_and_can_only_narrow_the_selection() {
    let start = (1u64 << 54) + 1;
    let selection = Selection {
        image: "disk.img".into(),
        offset: start,
        length: 8192,
        sector: 4096,
        disk_size: start + 8192,
        filesystem: None,
    };
    let mut req = request(Tool::Ext, false, 0, 8192);
    req.offset = start.to_string();
    assert_eq!(selection.narrow(&req).unwrap(), (start, 8192));
    req.tool = Tool::Boot;
    assert!(selection.narrow(&req).is_err()); // unaligned
    req.offset = (start + 511).to_string();
    assert!(selection.narrow(&req).is_err()); // runs past partition
    req.length = "4096".into();
    assert_eq!(selection.narrow(&req).unwrap(), (start + 511, 4096));
    for invalid in [
        "",
        "0",
        "-1",
        "1e4",
        "+4096",
        "18446744073709551616",
        "18446744073709551615",
    ] {
        req.length = invalid.into();
        assert!(selection.narrow(&req).is_err());
    }
    req.length = "4096".into();
    req.sector = 3;
    assert!(selection.narrow(&req).is_err());
    assert_eq!(selection.bounds().offset, "18014398509481985");
}

// MBR with two sectors before a FAT12 volume and one after. Each FAT
// should mark cluster 2 as the end of the only live file's chain.
fn fat_disk(sector: usize) -> Vec<u8> {
    let mut disk = vec![0; 67 * sector];
    disk[450] = 1;
    disk[454] = 2;
    disk[458] = 64;
    disk[510..512].copy_from_slice(&[0x55, 0xaa]);
    disk[66 * sector..].fill(0xac);
    let v = &mut disk[2 * sector..];
    v[..3].copy_from_slice(&[0xeb, 0x3c, 0x90]);
    v[11..13].copy_from_slice(&(sector as u16).to_le_bytes());
    v[13] = 1;
    v[14] = 1;
    v[16] = 2;
    v[17] = (sector / 32) as u8;
    v[19] = 64;
    v[21] = 0xf8;
    v[22] = 1;
    v[510..512].copy_from_slice(&[0x55, 0xaa]);
    for i in [sector, 2 * sector] {
        v[i..i + 5].copy_from_slice(&[0xf8, 0xff, 0xff, 0xff, 0x0f]);
    }
    let entry = &mut v[3 * sector..];
    entry[..11].copy_from_slice(b"EXAMPLE BIN");
    entry[26] = 2;
    entry[28] = 1;
    disk
}

#[test]
fn compare_and_repair_fat_uses_selected_partition_and_fresh_native_copy() {
    for sector in [512, 4096] {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("disk.img");
        let dest = dir.path().join("restored.img");
        let original = fat_disk(sector);
        let mut damaged = original.clone();
        damaged[3 * sector + 3..3 * sector + 5].fill(0);
        fs::write(&src, &damaged).unwrap();
        let ws = Workspace::default();
        ws.lock().select_image(src.clone());
        let cancel = Cancel::default();
        ws.inspect(sector as u32, false, cancel.clone()).unwrap();
        let bounds = ws.selection(Some(0), &cancel).unwrap().bounds();
        assert_eq!(bounds.sector, sector as u32);
        assert_eq!(bounds.offset, (2 * sector).to_string());
        assert_eq!(bounds.length, (64 * sector).to_string());
        assert_eq!(bounds.disk_size, original.len().to_string());

        let req = |save| Request {
            partition: Some(0),
            sector: sector as u32,
            ..request(Tool::Fat, save, 2 * sector, 64 * sector)
        };
        let check = || {
            ws.run_volume(req(false), || panic!(), cancel.clone())
                .unwrap()
                .unwrap()
        };
        let report = check();
        assert!(report.summary.contains("table 2 can repair table 1"));
        assert!(report.can_save);
        assert!(report.destination.is_none());

        let pick = || Ok(Some(dest.clone()));
        assert!(
            ws.run_volume(req(true), || Ok(None), cancel.clone())
                .unwrap()
                .is_none()
        );
        let stop = Cancel::default();
        let abort = || {
            stop.cancel();
            pick()
        };
        assert!(ws.run_volume(req(true), abort, stop.clone()).is_err());
        assert!(!dest.exists());

        let saved = ws
            .run_volume(req(true), pick, cancel.clone())
            .unwrap()
            .unwrap();
        assert_eq!(saved.destination.as_ref(), Some(&dest));
        assert_eq!(fs::read(&dest).unwrap(), original);
        fs::write(&dest, b"keep me").unwrap();
        assert!(ws.run_volume(req(true), pick, cancel.clone()).is_err());
        assert_eq!(fs::read(&dest).unwrap(), b"keep me");
        assert_eq!(ws.lock().image.as_ref(), Some(&src));
        assert_eq!(fs::read(&src).unwrap(), damaged);
        ws.lock().select_image(src.clone());
        assert!(
            ws.run_volume(req(true), || panic!(), cancel.clone())
                .is_err()
        );
        fs::write(&src, original).unwrap();
        ws.inspect(sector as u32, false, cancel.clone()).unwrap();
        assert!(!check().can_save);
    }
}

#[test]
fn ext_discovery_returns_primary_and_backup_without_a_picker() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("ext.img");
    let base = 93;
    let len = 129 * 1024;
    let mut disk = vec![0; base + len];
    for (group, block) in [(0, 1), (1, 65)] {
        let sb = &mut disk[base + block * 1024..];
        sb[0] = 32;
        sb[4] = 129;
        sb[20] = 1;
        sb[32] = 64;
        sb[36] = 64;
        sb[40] = 16;
        sb[56..58].copy_from_slice(&[0x53, 0xef]);
        sb[90] = group;
    }
    fs::write(&image, &disk).unwrap();
    let ws = Workspace::default();
    ws.lock().select_image(image.clone());
    let run = |len, save| {
        ws.run_volume(
            request(Tool::Ext, save, base, len),
            || panic!(),
            Cancel::default(),
        )
    };
    let report = run(len, false).unwrap().unwrap();
    assert_eq!(
        report.superblocks,
        [
            ("0".into(), "1".into(), (base + 1024).to_string()),
            ("1".into(), "65".into(), (base + 65 * 1024).to_string()),
        ]
    );
    assert!(!report.can_save);
    assert!(run(len, true).is_err());
    assert!(
        run(len - 1024, false)
            .unwrap()
            .unwrap()
            .superblocks
            .is_empty()
    );
    assert_eq!(fs::read(&image).unwrap(), disk);
}

#[test]
fn repair_offered_only_when_one_mft_prefix_can_restore_the_other() {
    use ntfs::MftStatus::*;
    for status in [
        Ambiguous,
        Matching,
        BothInvalid,
        RepairPrimary,
        RepairMirror,
    ] {
        let result = Findings::mft(ntfs::MftReport {
            status,
            primary_offset: 9007199254740993,
            mirror_offset: 8192,
            record_size: 1024,
            mirrored_bytes: 4096,
            differing_records: vec![1, 3],
            primary_error: Some("bad record".into()),
            mirror_error: None,
        });
        assert_eq!(
            result.can_save,
            matches!(status, RepairPrimary | RepairMirror)
        );
        assert!(result.summary.contains("9007199254740993"));
        assert!(result.summary.contains("bad record"));
    }
}

#[test]
fn unsupported_metadata_does_not_create_a_copy() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("blank.img");
    let dest = dir.path().join("restored.img");
    let ws = Workspace::default();
    let len = 128 * 512;
    fs::write(&src, vec![0; len]).unwrap();
    ws.lock().select_image(src);
    for tool in [
        Tool::Mft,
        Tool::Ntfs,
        Tool::Boot,
        Tool::Fat,
        Tool::FatBoot,
        Tool::Hfs,
    ] {
        let req = request(tool, true, 0, len);
        assert!(
            ws.run_volume(req, || Ok(Some(dest.clone())), Cancel::default())
                .is_err()
        );
        assert!(!dest.exists());
    }
}

#[path = "../../../tests/common/ntfs.rs"]
mod ntfs_image;

#[test]
fn ntfs_workflows_recheck_bounds_and_restore_damaged_metadata() {
    use ntfs_image::*;
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("ntfs.img");
    let ws = Workspace::default();
    ws.lock().select_image(src.clone());
    let original = fixture(SECTOR);
    let length = (CLUSTERS + 1) * SECTOR;
    let cancel = Cancel::default();
    for tool in [Tool::Mft, Tool::Ntfs] {
        let mut disk = original.clone();
        let dest = if matches!(tool, Tool::Mft) {
            disk[BASE + PRIMARY * SECTOR + 510] ^= 1;
            dir.path().join("mft.img")
        } else {
            disk[BASE..BASE + SECTOR].fill(0);
            disk[BASE + length - SECTOR..BASE + length].fill(0);
            dir.path().join("headers.img")
        };
        fs::write(&src, &disk).unwrap();
        let check =
            |len| ws.run_volume(request(tool, false, BASE, len), || panic!(), cancel.clone());
        assert!(check(length - SECTOR).is_err());
        let preview = check(length).unwrap().unwrap();
        assert!(preview.can_save);
        assert!(
            preview
                .summary
                .contains(&(BASE + MIRROR * SECTOR).to_string())
        );
        let pick = || Ok(Some(dest.clone()));
        assert!(
            ws.run_volume(
                request(tool, true, BASE, length - SECTOR),
                pick,
                cancel.clone()
            )
            .is_err()
        );
        assert!(!dest.exists());
        ws.run_volume(request(tool, true, BASE, length), pick, cancel.clone())
            .unwrap()
            .unwrap();
        assert_eq!(fs::read(&src).unwrap(), disk);
        assert_eq!(
            ntfs::check_mft(&dest, BASE as u64, &cancel).unwrap().status,
            ntfs::MftStatus::Matching
        );
        if matches!(tool, Tool::Mft) {
            assert_eq!(fs::read(dest).unwrap(), original);
        }
    }
}

#[test]
fn volume_range_inside_padded_image_restores_only_the_fat_signature() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("fat.img");
    let dest = dir.path().join("restored.img");
    let original = fat_disk(512);
    let mut disk = original.clone();
    disk[1024 + 510..1024 + 512].fill(0);
    fs::write(&src, &disk).unwrap();
    let ws = Workspace::default();
    ws.lock().select_image(src.clone());
    let req = request(Tool::FatBoot, true, 1024, 64 * 512);
    let result = ws
        .run_volume(req, || Ok(Some(dest.clone())), Cancel::default())
        .unwrap()
        .unwrap();
    assert!(result.summary.contains("FAT12"));
    assert_eq!(fs::read(src).unwrap(), disk);
    assert_eq!(fs::read(dest).unwrap(), original);
}
