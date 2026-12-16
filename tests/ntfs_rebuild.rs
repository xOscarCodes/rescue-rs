//! Recover only redundant NTFS volume headers, always into a new raw image.
use rescue::{
    Cancel,
    ntfs::{MftStatus, check_mft, inspect_boot_rebuild, rebuild_boot},
};
use std::{fs, io, process::Command};

#[path = "common/ntfs.rs"]
mod ntfs_image;
use ntfs_image::*;

fn erase(b: &mut [u8], cluster: usize) {
    let last = BASE + CLUSTERS * cluster;
    b[BASE..BASE + SECTOR].fill(0);
    b[last..last + SECTOR].fill(0);
}

#[test]
fn inferred_geometry_and_unaffected_bytes_match_for_either_record_encoding() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let cancel = Cancel::default();
    for cluster in [512, 8192] {
        let src = tmp.path().join(format!("source-{cluster}"));
        let dst = tmp.path().join(format!("output-{cluster}"));
        let mut lost = fixture(cluster);
        let length = (CLUSTERS * cluster + SECTOR) as u64;
        erase(&mut lost, cluster);
        fs::write(&src, &lost)?;
        let base = BASE as u64;
        let preview = inspect_boot_rebuild(&src, base, length, 512, &cancel)?;
        assert!(fs::read(&src)? == lost);
        assert_eq!(preview.mft_offset, (BASE + PRIMARY * cluster) as u64);
        assert_eq!(preview.mirror_offset, (BASE + MIRROR * cluster) as u64);
        assert_eq!(preview.cluster_size, cluster as u64);
        assert_eq!(preview.record_size, RECORD as u64);
        assert_eq!(preview.index_size, 4096);
        assert_eq!(preview.sector_size, 512);
        assert!(!preview.serial_preserved);
        let r = rebuild_boot(&src, &dst, base, length, 512, &cancel)?;
        assert_eq!(preview, r);
        assert_eq!(check_mft(&dst, base, &cancel)?.status, MftStatus::Matching);
        let mut bytes = fs::read(&dst)?;
        let last = BASE + CLUSTERS * cluster;
        assert_eq!(r.primary_offset, base);
        assert_eq!(r.backup_offset, last as u64);
        assert_eq!(bytes[BASE..BASE + SECTOR], bytes[last..last + SECTOR]);
        assert_eq!(bytes[BASE + 64], if cluster == 512 { 2 } else { 246 });
        assert_eq!(bytes[BASE + 68], if cluster == 512 { 8 } else { 244 });
        erase(&mut bytes, cluster);
        assert!(bytes == lost);
        assert!(fs::read(&src)? == lost);
    }
    Ok(())
}

#[test]
fn preserves_identifiable_serial_and_never_duplicates_untrusted_code() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let dst = tmp.path().join("copy");
    let cancel = Cancel::default();
    let mut b = fixture(SECTOR);
    let last = BASE + CLUSTERS * SECTOR;
    let len = ((CLUSTERS + 1) * SECTOR) as u64;
    set(&mut b, BASE + 72, *b"12345678");
    b[BASE + 510] = 0;
    b[BASE + 120] = 37;
    b[last..last + SECTOR].fill(0);
    fs::write(&src, &b)?;
    let report = rebuild_boot(&src, &dst, BASE as u64, len, 512, &cancel)?;
    assert!(report.serial_preserved);
    let out = fs::read(&dst)?;
    for pos in [BASE, last] {
        assert_eq!(&out[pos + 72..pos + 80], b"12345678");
    }
    assert_eq!(out[BASE + 120], 37);
    assert_eq!(out[last + 120], 0);
    assert!(fs::read(&src)? == b);
    Ok(())
}

#[test]
fn refuses_valid_or_conflicting_boot_sectors_unsupported_bounds_and_damaged_metadata()
-> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let dst = tmp.path().join("copy");
    let cancel = Cancel::default();
    let original = fixture(SECTOR);
    let last = BASE + CLUSTERS * SECTOR;
    let len = ((CLUSTERS + 1) * SECTOR) as u64;
    let mut lost = original.clone();
    erase(&mut lost, SECTOR);
    let refuse = |b: &[u8], base: u64, length: u64, sector: u32| -> io::Result<()> {
        fs::write(&src, b)?;
        assert!(inspect_boot_rebuild(&src, base, length, sector, &cancel).is_err());
        assert!(rebuild_boot(&src, &dst, base, length, sector, &cancel).is_err());
        assert!(!dst.exists());
        assert!(fs::read(&src)? == b);
        Ok(())
    };
    let base = BASE as u64;
    refuse(&original, base, len, 512)?;
    for at in [BASE, last] {
        let mut one = original.clone();
        one[at..at + SECTOR].fill(0);
        refuse(&one, base, len, 512)?;
    }
    let mut conflicting = original.clone();
    for at in [BASE, last] {
        conflicting[at + 510] = 0;
        set(&mut conflicting, at + 72, (at as u64).to_le_bytes());
    }
    refuse(&conflicting, base, len, 512)?;
    let mut other = lost.clone();
    set(&mut other, BASE + 3, *b"-FVE-FS-");
    refuse(&other, base, len, 512)?;
    let mut disk = lost.clone();
    set(&mut disk, BASE + SECTOR, *b"EFI PART");
    refuse(&disk, base, len, 512)?;
    for at in [
        BASE + PRIMARY * SECTOR + 510,
        BASE + MIRROR * SECTOR + 8,
        BASE + PRIMARY * SECTOR + 8 * RECORD + 510,
        BASE + MAP * SECTOR + MIRROR / 8,
    ] {
        let mut damaged = lost.clone();
        damaged[at] ^= 1;
        refuse(&damaged, base, len, 512)?;
    }
    let mut no_index = lost.clone();
    set(
        &mut no_index,
        BASE + PRIMARY * SECTOR + 5 * RECORD,
        file(5, ".", vec![]),
    );
    refuse(&no_index, base, len, 512)?;
    for (offset, length, sector) in [
        (base, len - 512, 512),
        (base, len + 512, 512),
        (base, len, 0),
        (base, len, 4096),
        (u64::MAX, len, 512),
        (base, u64::MAX, 512),
    ] {
        refuse(&lost, offset, length, sector)?;
    }
    Ok(())
}

#[test]
fn refuses_competing_table_pairs_no_clobber_and_cancellation() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("source");
    let dst = tmp.path().join("copy");
    let cancel = Cancel::default();
    let base = BASE as u64;
    let length = ((CLUSTERS + 1) * SECTOR) as u64;
    let mut lost = fixture(SECTOR);
    erase(&mut lost, SECTOR);
    let mut conflicting = lost.clone();
    let at = BASE + 48 * SECTOR;
    conflicting.copy_within(
        BASE + PRIMARY * SECTOR..BASE + PRIMARY * SECTOR + 12 * RECORD,
        at,
    );
    set(
        &mut conflicting,
        at,
        file(
            0,
            "$MFT",
            vec![data(SECTOR, 48, 16 * RECORD), resident(0xb0, &[0xff; 8])],
        ),
    );
    set(
        &mut conflicting,
        at + RECORD,
        file(1, "$MFTMirr", vec![data(SECTOR, 112, 4 * RECORD)]),
    );
    conflicting.copy_within(at..at + 4 * RECORD, BASE + 112 * SECTOR);
    fs::write(&src, &conflicting)?;
    assert!(rebuild_boot(&src, &dst, base, length, 512, &cancel).is_err());
    assert!(!dst.exists());
    fs::write(&src, &lost)?;
    fs::write(&dst, b"existing")?;
    assert!(rebuild_boot(&src, &dst, base, length, 512, &cancel).is_err());
    assert_eq!(fs::read(&dst)?, b"existing");
    assert!(rebuild_boot(&src, &src, base, length, 512, &cancel).is_err());
    cancel.cancel();
    assert!(inspect_boot_rebuild(&src, base, length, 512, &cancel).is_err());
    assert!(
        rebuild_boot(
            &src,
            &tmp.path().join("stopped"),
            base,
            length,
            512,
            &cancel
        )
        .is_err()
    );
    assert!(fs::read(&src)? == lost);
    assert_eq!(fs::read_dir(tmp.path())?.count(), 2);
    Ok(())
}

#[test]
#[ignore = "requires mkntfs, ntfscp and ntfsls from NTFS-3G on PATH"]
fn native_ntfs_images() -> io::Result<()> {
    let cancel = Cancel::default();
    for (sector, cluster) in [(512u32, 512u32), (512, 4096), (4096, 4096), (512, 65536)] {
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("source");
        let dst = tmp.path().join("copy");
        let marker = tmp.path().join("marker");
        let length = 32 << 20;
        fs::File::create(&src)?.set_len(length)?;
        assert!(
            Command::new("mkntfs")
                .args(["-FQ", "-s", &sector.to_string(), "-c", &cluster.to_string()])
                .arg(&src)
                .output()?
                .status
                .success()
        );
        fs::write(&marker, b"NTFS rebuild test")?;
        assert!(
            Command::new("ntfscp")
                .arg(&src)
                .arg(&marker)
                .arg("/marker.txt")
                .output()?
                .status
                .success()
        );
        let mut lost = fs::read(&src)?;
        let last = lost.len() - sector as usize;
        lost[..sector as usize].fill(0);
        lost[last..].fill(0);
        fs::write(&src, &lost)?;
        let report = rebuild_boot(&src, &dst, 0, length, sector, &cancel)?;
        assert_eq!(report.cluster_size, u64::from(cluster));
        assert_eq!(report.sector_size, sector);
        let list = Command::new("ntfsls").arg(&dst).output()?;
        assert!(list.status.success());
        assert!(
            String::from_utf8_lossy(&list.stdout)
                .lines()
                .any(|n| n == "marker.txt")
        );
        let restored = fs::read(&dst)?;
        assert!(fs::read(&src)? == lost);
        assert!(restored[512..last] == lost[512..last]);
        assert!(restored[last + 512..] == lost[last + 512..]);
    }
    Ok(())
}
