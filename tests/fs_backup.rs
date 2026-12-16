//! Read-only recovery from generated, embedded volumes with wiped boot regions.
use rescue::{
    Cancel,
    filesystem::{
        self, Backup, CopyOptions, Filesystem, copy_with_backup, list_with_backup,
        recover_with_backup,
    },
};
use sha2::{Digest, Sha256};
use std::{fs, io};
#[path = "common/boot.rs"]
mod boot_image;
#[path = "common/ntfs.rs"]
mod ntfs_image;
use boot_image::*;

const PAYLOAD: &[u8] = b"saved data";

fn fat_file(ss: usize) -> Vec<u8> {
    let mut b = fat32(ss, 6);
    for table in [48, 49] {
        put32(&mut b, table * ss + 12, 0x0fff_ffff);
    }
    let root = &mut b[50 * ss..];
    root[..11].copy_from_slice(b"NOTE    TXT");
    root[11] = 0x20;
    put16(root, 26, 3);
    put32(root, 28, PAYLOAD.len());
    root[ss..ss + PAYLOAD.len()].copy_from_slice(PAYLOAD);
    b
}

fn exfat_file(ss: usize) -> Vec<u8> {
    let mut b = exfat(ss);
    // Cluster 2 holds the bitmap, 3 the root, 4 a contiguous stream.
    b[25 * ss] = 7;
    let root = &mut b[26 * ss..];
    root[0] = 0x81;
    put32(root, 20, 2);
    put32(root, 24, (BLOCKS - 25).div_ceil(8));
    let slots = &mut root[32..128];
    slots[0] = 0x85;
    slots[1] = 2;
    slots[4] = 0x20;
    slots[32] = 0xc0;
    slots[33] = 3;
    slots[35] = 8;
    put64(slots, 40, PAYLOAD.len() as u64);
    put32(slots, 52, 4);
    put64(slots, 56, PAYLOAD.len() as u64);
    slots[64] = 0xc1;
    for (i, c) in "NOTE.TXT".encode_utf16().enumerate() {
        put16(slots, 66 + 2 * i, c as usize);
    }
    let sum = slots[..2]
        .iter()
        .chain(&slots[4..])
        .fold(0u16, |sum, &byte| {
            sum.rotate_right(1).wrapping_add(byte.into())
        });
    put16(slots, 2, sum as usize);
    root[ss..ss + PAYLOAD.len()].copy_from_slice(PAYLOAD);
    b
}

fn ntfs_file() -> Vec<u8> {
    use ntfs_image::*;
    // Expand the 16-record fixture to include one ordinary user record.
    let mut b = fixture(SECTOR);
    let table = file(
        0,
        "$MFT",
        vec![
            data(SECTOR, PRIMARY, 17 * RECORD),
            resident(0xb0, &[0xff; 8]),
        ],
    );
    for at in [PRIMARY, MIRROR] {
        set(&mut b, BASE + at * SECTOR, table);
    }
    let note = file(16, "NOTE.TXT", vec![resident(0x80, PAYLOAD)]);
    set(&mut b, BASE + PRIMARY * SECTOR + 16 * RECORD, note);
    b[BASE..BASE + (CLUSTERS + 1) * SECTOR].to_vec()
}

#[test]
fn listing_recovery_and_tree_copy_reuse_validated_backups() -> io::Result<()> {
    let cancel = Cancel::default();
    for (kind, ss, erased, volume) in [
        (Filesystem::Fat, SS, 1, fat_file(SS)),
        (Filesystem::Fat, 4096, 1, fat_file(4096)),
        (Filesystem::Exfat, SS, 12, exfat_file(SS)),
        (Filesystem::Exfat, 4096, 12, exfat_file(4096)),
        (Filesystem::Ntfs, SS, 1, ntfs_file()),
    ] {
        let dir = tempfile::tempdir()?;
        let src = dir.path().join("image");
        let dest = dir.path().join("note");
        let tree = dir.path().join("tree");
        let backup = Backup {
            sector: ss as u32,
            length: volume.len() as u64,
        };
        let base = 2 * ss;
        let mut disk = vec![0xcc; base + volume.len() + 8192];
        disk[base..base + volume.len()].copy_from_slice(&volume);
        fs::write(&src, &disk)?;
        let offset = base as u64;
        let mut good = vec![];
        filesystem::list(&src, offset, &cancel, |e| good.push(e))?;
        assert_eq!(good.len(), 1);
        assert_eq!(good[0].filesystem, kind);
        assert!(list_with_backup(&src, offset, backup, &cancel, |_| {}).is_err());
        disk[base..base + erased * ss].fill(0);
        fs::write(&src, &disk)?;
        assert!(filesystem::list(&src, offset, &cancel, |_| {}).is_err());
        let mut recovered = vec![];
        list_with_backup(&src, offset, backup, &cancel, |e| recovered.push(e))?;
        assert_eq!(
            serde_json::to_value(&good)?,
            serde_json::to_value(&recovered)?
        );
        let id = recovered[0].id;
        let hash = recover_with_backup(&src, offset, backup, id, &dest, &cancel)?;
        assert_eq!(hash, format!("{:x}", Sha256::digest(PAYLOAD)));
        assert!(recover_with_backup(&src, offset, backup, id, &dest, &cancel).is_err());
        assert_eq!(fs::read(dest)?, PAYLOAD);
        let opts = CopyOptions::default();
        let summary = copy_with_backup(&src, offset, backup, &tree, &opts, &cancel, |r| {
            assert_eq!(r.sha256, hash)
        })?;
        assert_eq!(summary.files, 1);
        assert!(filesystem::verify_copy(&tree, &cancel)?.ok());
        assert_eq!(fs::read(tree.join("files/NOTE.TXT"))?, PAYLOAD);
        assert_eq!(fs::read(src)?, disk);
        assert_eq!(fs::read_dir(dir.path())?.count(), 3);
    }
    Ok(())
}

#[test]
fn rejects_wrong_lengths_conflict_cancellation_and_bad_donors() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk");
    let dest = dir.path().join("copy");
    let cancel = Cancel::default();
    for (mut disk, erased, bad) in [
        (fat_file(SS), 1, 48 * SS + 8),
        (exfat_file(SS), 12, 23 * SS),
        (ntfs_file(), 1, ntfs_image::MIRROR * SS + 510),
    ] {
        let length = disk.len() as u64;
        let backup = Backup {
            length,
            sector: SS as u32,
        };
        disk[..erased * SS].fill(0);
        disk.resize(disk.len() + SS, 0);
        fs::write(&src, &disk)?;
        for (offset, len, sector) in [
            (0, length - 512, 512),
            (0, length + 512, 512),
            (0, length, 1024),
            (0, length, 0),
            (0, u64::MAX, 512),
            (1, length, 512),
            (u64::MAX - 511, length, 512),
        ] {
            assert!(
                list_with_backup(
                    &src,
                    offset,
                    Backup {
                        length: len,
                        sector
                    },
                    &cancel,
                    |_| panic!()
                )
                .is_err()
            );
        }
        let stopped = Cancel::default();
        stopped.cancel();
        assert!(list_with_backup(&src, 0, backup, &stopped, |_| panic!()).is_err());
        assert!(
            copy_with_backup(
                &src,
                0,
                backup,
                &dest,
                &CopyOptions::default(),
                &stopped,
                |_| panic!()
            )
            .is_err()
        );
        disk[3..11].copy_from_slice(b"-FVE-FS-");
        fs::write(&src, &disk)?;
        assert!(list_with_backup(&src, 0, backup, &cancel, |_| panic!()).is_err());
        disk[3..11].fill(0);
        disk[bad] ^= 1;
        fs::write(&src, &disk)?;
        assert!(
            copy_with_backup(
                &src,
                0,
                backup,
                &dest,
                &CopyOptions::default(),
                &cancel,
                |_| panic!()
            )
            .is_err()
        );
        assert!(!dest.exists());
        assert_eq!(fs::read(&src)?, disk);
    }
    Ok(())
}

#[test]
fn ewf_volume_lengths_and_ids_use_logical_bytes() -> io::Result<()> {
    use ewf_image::{EwfWriter, WriteCompression, WriteFormat, WriteOptions};
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk.E01");
    let dest = dir.path().join("file");
    let mut disk = fat_file(SS);
    disk[..SS].fill(0);
    let mut writer = EwfWriter::create(
        &src,
        WriteOptions {
            format: WriteFormat::Ewf1Physical,
            compression: WriteCompression::Zlib,
            ..WriteOptions::default()
        },
    )
    .map_err(io::Error::other)?;
    writer.write_all(&disk).map_err(io::Error::other)?;
    writer.finish().map_err(io::Error::other)?;
    let before = fs::read(&src)?;
    let backup = Backup {
        length: disk.len() as u64,
        sector: SS as u32,
    };
    recover_with_backup(&src, 0, backup, (50 * SS) as u64, &dest, &Cancel::default())?;
    assert_eq!(fs::read(dest)?, PAYLOAD);
    assert_eq!(fs::read(&src)?, before);
    Ok(())
}

#[test]
fn later_fat32_backup_must_be_unique_and_locate_itself() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk");
    let cancel = Cancel::default();
    let mut disk = fat_file(SS);
    disk.copy_within(0..SS, 42 * SS);
    put16(&mut disk, 42 * SS + 50, 42);
    disk[..SS].fill(0);
    let backup = Backup {
        length: disk.len() as u64,
        sector: SS as u32,
    };
    // Both sector 6 and 42 claim to be the surviving record.
    fs::write(&src, &disk)?;
    assert!(list_with_backup(&src, 0, backup, &cancel, |_| panic!()).is_err());
    disk[6 * SS..7 * SS].fill(0);
    fs::write(&src, &disk)?;
    let mut names = Vec::new();
    list_with_backup(&src, 0, backup, &cancel, |e| names.push(e.path))?;
    assert_eq!(names, ["/NOTE.TXT"]);
    put16(&mut disk, 42 * SS + 50, 41);
    fs::write(&src, &disk)?;
    assert!(list_with_backup(&src, 0, backup, &cancel, |_| panic!()).is_err());
    Ok(())
}

#[test]
fn source_checks_still_apply_after_backup_validation() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk");
    let mut disk = fat_file(SS);
    disk[..SS].fill(0);
    fs::write(&src, &disk)?;
    let backup = Backup {
        length: disk.len() as u64,
        sector: SS as u32,
    };
    let result = list_with_backup(&src, 0, backup, &Cancel::default(), |_| {
        fs::write(&src, b"changed").unwrap();
    });
    assert!(result.is_err());
    assert_eq!(fs::read(src)?, b"changed");
    Ok(())
}

#[test]
fn primary_only_and_changed_backup_never_fall_back_to_unverified_geometry() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk");
    let dst = dir.path().join("file");
    let cancel = Cancel::default();
    let mut disk = fat_file(SS);
    let backup = Backup {
        length: disk.len() as u64,
        sector: SS as u32,
    };
    disk[6 * SS..7 * SS].fill(0);
    fs::write(&src, &disk)?;
    assert!(list_with_backup(&src, 0, backup, &cancel, |_| panic!()).is_err());
    disk.copy_within(0..SS, 6 * SS);
    disk[510] ^= 1; // A partly recognizable primary with a damaged signature.
    fs::write(&src, &disk)?;
    let mut id = None;
    list_with_backup(&src, 0, backup, &cancel, |e| id = Some(e.id))?;
    disk[6 * SS + 67] ^= 1; // A stale backup with a different volume serial.
    fs::write(&src, &disk)?;
    assert!(recover_with_backup(&src, 0, backup, id.unwrap(), &dst, &cancel).is_err());
    assert!(!dst.exists());
    Ok(())
}

#[test]
fn a_corrupt_ntfs_run_cannot_export_the_virtual_boot_record() -> io::Result<()> {
    use ntfs_image::*;
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk");
    let dst = dir.path().join("file");
    let mut disk = ntfs_file();
    disk[..SECTOR].fill(0);
    let note = file(16, "NOTE.TXT", vec![data(SECTOR, 0, SECTOR)]);
    set(&mut disk, PRIMARY * SECTOR + 16 * RECORD, note);
    let backup = Backup {
        length: disk.len() as u64,
        sector: SECTOR as u32,
    };
    fs::write(&src, &disk)?;
    recover_with_backup(&src, 0, backup, 16, &dst, &Cancel::default())?;
    assert_eq!(fs::read(dst)?, &disk[..SECTOR]);
    Ok(())
}

#[cfg(feature = "cli")]
#[test]
fn cli_backup_options_apply_to_listing_individual_files_and_verified_trees() -> io::Result<()> {
    use std::process::Command;
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let mut volume = fat_file(SS);
    volume[..SS].fill(0);
    let length = volume.len().to_string();
    let mut image = vec![0x33; 2 * SS];
    image.extend(volume);
    fs::write(root.join("case"), &image)?;
    let run = |op: &str, extra: &[&str]| {
        let r = Command::new(env!("CARGO_BIN_EXE_rescue"))
            .current_dir(root)
            .args([
                "--json",
                op,
                "case",
                "--offset",
                &(2 * SS).to_string(),
                "--use-backup",
                "--length",
                &length,
            ])
            .args(extra)
            .output()
            .unwrap();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        String::from_utf8(r.stdout).unwrap()
    };
    let record: serde_json::Value = serde_json::from_str(&run("fs-list", &[]))?;
    let id = record["id"].as_u64().unwrap().to_string();
    run("fs-recover", &["--id", &id, "-o", "saved"]);
    assert_eq!(fs::read(root.join("saved"))?, PAYLOAD);
    run("fs-copy", &["-o", "tree"]);
    assert!(rescue::verify(&root.join("tree"))?.ok());
    assert_eq!(fs::read(root.join("case"))?, image);
    Ok(())
}
