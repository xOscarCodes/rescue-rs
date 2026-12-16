//! Portable MFT/MFTMirr image fixtures and an optional check with NTFS-3G.
use rescue::{
    Cancel,
    ntfs::{MftStatus, check_mft, repair_mft},
};
use std::{fs, io, process::Command};

#[path = "common/ntfs.rs"]
mod ntfs_image;
use ntfs_image::*;

#[test]
fn either_direction_restores_only_the_indicated_bytes() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let cancel = Cancel::default();
    for cluster in [512, 8192] {
        let pristine = fixture(cluster);
        let span = cluster.max(4 * RECORD);
        for (lcn, expected) in [
            (PRIMARY, MftStatus::RepairPrimary),
            (MIRROR, MftStatus::RepairMirror),
        ] {
            let dst = temp.path().join(format!("copy-{cluster}-{lcn}"));
            let pos = BASE + lcn * cluster;
            let mut damaged = pristine.clone();
            // Break every FILE in the prefix, including $Bitmap with a large cluster.
            for i in (pos..pos + span).step_by(RECORD) {
                damaged[i + 510] ^= 1;
            }
            fs::write(&src, &damaged)?;
            let length = (damaged.len() - BASE) as u64;
            assert!(rescue::ntfs::check_mft_in(&src, BASE as u64, u64::MAX, &cancel).is_err());
            assert!(rescue::ntfs::repair_mft_in(&src, &dst, BASE as u64, 4096, &cancel).is_err());
            assert!(!dst.exists());
            let report = rescue::ntfs::check_mft_in(&src, BASE as u64, length, &cancel)?;
            assert_eq!(report.status, expected, "{report:?}");
            assert_eq!(report.primary_offset, (BASE + PRIMARY * cluster) as u64);
            assert_eq!(report.mirror_offset, (BASE + MIRROR * cluster) as u64);
            assert_eq!(report.record_size, RECORD as u64);
            assert_eq!(report.mirrored_bytes, span as u64);
            assert_eq!(
                report.differing_records,
                (0..(span / RECORD) as u64).collect::<Vec<_>>()
            );
            assert_eq!(report.primary_error.is_some(), lcn == PRIMARY);
            assert_eq!(report.mirror_error.is_some(), lcn == MIRROR);
            assert_eq!(
                repair_mft(&src, &dst, BASE as u64, &cancel)?.status,
                expected
            );
            assert_eq!(
                check_mft(&dst, BASE as u64, &cancel)?.status,
                MftStatus::Matching
            );
            assert!(fs::read(&src)? == damaged);
            assert!(fs::read(&dst)? == pristine);
        }
    }
    Ok(())
}

#[test]
fn refuses_stale_ambiguous_split_and_matching_copies() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let dst = temp.path().join("copy");
    let p = BASE + PRIMARY * SECTOR;
    let m = BASE + MIRROR * SECTOR;
    let map = BASE + MAP * SECTOR;
    let cancel = Cancel::default();
    for (changes, expected) in [
        (vec![], MftStatus::Matching),
        (vec![p + 8], MftStatus::Ambiguous), // competing log sequence
        (vec![p + 510, m + RECORD + 510], MftStatus::BothInvalid),
        (vec![p, m], MftStatus::BothInvalid), // equal and corrupt
        (vec![p + 510, p + 2 * RECORD + 8], MftStatus::Ambiguous),
        (vec![m + 510, map + MIRROR / 8], MftStatus::BothInvalid), // mirror marked free
        (vec![m + 510, p + 5 * RECORD + 22], MftStatus::BothInvalid), // root missing
    ] {
        let mut b = fixture(SECTOR);
        for i in changes {
            b[i] ^= 1;
        }
        fs::write(&src, &b)?;
        let report = check_mft(&src, BASE as u64, &cancel)?;
        assert_eq!(report.status, expected, "{report:?}");
        assert!(repair_mft(&src, &dst, BASE as u64, &cancel).is_err());
        assert!(!dst.exists());
        assert!(fs::read(&src)? == b);
    }
    Ok(())
}

#[test]
fn refuses_inconsistent_geometry_overlaps_cancellation_and_clobber() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let dst = temp.path().join("copy");
    let cancel = Cancel::default();
    let mut damaged = fixture(SECTOR);
    damaged[BASE + MIRROR * SECTOR..BASE + MIRROR * SECTOR + 4 * RECORD].fill(0);
    let backup = BASE + CLUSTERS * SECTOR;
    for i in [0, 28, 40, 56, 64, 68, 510] {
        let mut broken = damaged.clone();
        if i == 56 {
            broken[BASE + i] = (PRIMARY + 1) as u8;
            broken[backup + i] = (PRIMARY + 1) as u8;
        } else {
            broken[BASE + i] ^= 1;
        }
        fs::write(&src, broken)?;
        assert!(
            check_mft(&src, BASE as u64, &cancel).is_err(),
            "boot offset {i}"
        );
        assert!(repair_mft(&src, &dst, BASE as u64, &cancel).is_err());
        assert!(!dst.exists());
    }
    fs::write(&src, &damaged[..backup + 511])?;
    assert!(check_mft(&src, BASE as u64, &cancel).is_err());
    fs::write(&src, &damaged)?;
    assert_eq!(
        check_mft(&src, BASE as u64, &cancel)?.status,
        MftStatus::RepairMirror
    );
    assert!(check_mft(&src, u64::MAX, &cancel).is_err());
    assert!(repair_mft(&src, &src, BASE as u64, &cancel).is_err());
    fs::write(&dst, b"keep")?;
    assert_eq!(
        repair_mft(&src, &dst, BASE as u64, &cancel)
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(&dst)?, b"keep");
    cancel.cancel();
    assert!(check_mft(&src, BASE as u64, &cancel).is_err());
    assert!(repair_mft(&src, &temp.path().join("stopped"), BASE as u64, &cancel).is_err());
    assert_eq!(fs::read_dir(temp.path())?.count(), 2);
    assert!(fs::read(&src)? == damaged);
    Ok(())
}

#[test]
#[ignore = "requires mkntfs, ntfscp and ntfsls from NTFS-3G on PATH"]
fn native_ntfs_images() -> io::Result<()> {
    let cancel = Cancel::default();
    for (sector, cluster) in [
        ("512", "4096"),
        ("4096", "4096"),
        ("512", "8192"),
        ("512", "65536"),
    ] {
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("source");
        fs::File::create(&src)?.set_len(32 << 20)?;
        assert!(
            Command::new("mkntfs")
                .args(["-FQ", "-s", sector, "-c", cluster])
                .arg(&src)
                .output()?
                .status
                .success()
        );
        let marker = tmp.path().join("marker");
        fs::write(&marker, b"NTFS restoration test\n")?;
        assert!(
            Command::new("ntfscp")
                .arg(&src)
                .arg(&marker)
                .arg("/keep.txt")
                .output()?
                .status
                .success()
        );
        let original = fs::read(&src)?;
        let r = check_mft(&src, 0, &cancel)?;
        assert_eq!(r.status, MftStatus::Matching, "{r:?}");
        for offset in [r.primary_offset, r.mirror_offset] {
            let mut corrupt = original.clone();
            let pos = offset as usize;
            corrupt[pos..pos + r.mirrored_bytes as usize].fill(0);
            fs::write(&src, &corrupt)?;
            let dst = tmp.path().join(format!("restored-{offset}"));
            repair_mft(&src, &dst, 0, &cancel)?;
            assert!(fs::read(&src)? == corrupt);
            assert!(fs::read(&dst)? == original);
            let list = Command::new("ntfsls").arg(&dst).output()?;
            assert!(list.status.success());
            assert!(
                String::from_utf8_lossy(&list.stdout)
                    .lines()
                    .any(|name| name == "keep.txt")
            );
        }
    }
    Ok(())
}

#[test]
fn distinguishes_malformed_mapping_pairs_from_two_plausible_mirror_locations() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let dst = temp.path().join("copy");
    let cancel = Cancel::default();
    let pristine = fixture(SECTOR);
    let mut damaged = pristine.clone();
    let at = BASE + PRIMARY * SECTOR + RECORD;
    let mut mapping = data(SECTOR, MIRROR, 4 * RECORD);
    mapping[65] = 0; // zero-length run
    set(&mut damaged, at, file(1, "$MFTMirr", vec![mapping]));
    fs::write(&src, &damaged)?;
    let r = repair_mft(&src, &dst, BASE as u64, &cancel)?;
    assert_eq!(r.status, MftStatus::RepairPrimary);
    assert_eq!(r.differing_records, [1]);
    assert!(fs::read(&dst)? == pristine);

    // The first four sectors match the declared start, but the rest of the
    // stream has moved. Never patch eight contiguous sectors on this evidence.
    let mut replaced = data(SECTOR, MIRROR, 4 * RECORD);
    set(&mut replaced, 64, [0x11, 4, MIRROR as u8, 0x11, 4, 40, 0]);
    set(&mut damaged, at, file(1, "$MFTMirr", vec![replaced]));
    fs::write(&src, &damaged)?;
    let r = check_mft(&src, BASE as u64, &cancel)?;
    assert_eq!(r.status, MftStatus::Ambiguous);
    assert!(r.primary_error.is_some());
    assert!(r.mirror_error.is_none());
    let refused = temp.path().join("refused");
    assert!(repair_mft(&src, &refused, BASE as u64, &cancel).is_err());
    assert!(!refused.exists());

    let mirror = BASE + MIRROR * SECTOR;
    damaged[mirror..mirror + 4 * RECORD].fill(0);
    fs::write(&src, &damaged)?;
    assert_eq!(
        check_mft(&src, BASE as u64, &cancel)?.status,
        MftStatus::BothInvalid
    );
    assert!(repair_mft(&src, &refused, BASE as u64, &cancel).is_err());
    assert!(!refused.exists());
    Ok(())
}

#[test]
fn rejects_donor_whose_transaction_log_occupies_the_mirror() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let dst = temp.path().join("copy");
    let cancel = Cancel::default();
    let mut b = fixture(SECTOR);
    let log = file(2, "$LogFile", vec![data(SECTOR, MIRROR, 4 * RECORD)]);
    set(&mut b, BASE + PRIMARY * SECTOR + 2 * RECORD, log);
    let mirror = BASE + MIRROR * SECTOR;
    b[mirror..mirror + 4 * RECORD].fill(0);
    fs::write(&src, &b)?;
    let report = check_mft(&src, BASE as u64, &cancel)?;
    assert_eq!(report.status, MftStatus::BothInvalid);
    assert!(repair_mft(&src, &dst, BASE as u64, &cancel).is_err());
    assert!(!dst.exists());
    assert!(fs::read(&src)? == b);
    Ok(())
}
