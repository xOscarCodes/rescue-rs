//! A separate journal_dev image, including the leading ext header and
//! a JBD2 log whose only registered user is the embedded filesystem.
use super::{BASE, BS, INODE, MAGIC, SB, UUID, be, block, crc, fixture, le, log};
use rescue::{Cancel, ext::replay_external_journal};
use std::{fs, io};

const OWNER: &[u8; 16] = b"external-fs-uuid";
const DEV: usize = 1024;
const HEADER: usize = slot(0);

const fn slot(i: usize) -> usize {
    (2 + i) * BS
}

fn pair(modern: bool) -> (Vec<u8>, Vec<u8>) {
    let mut disk = fixture(modern);
    let mut j = vec![0; slot(16)];
    disk[SB + 104..SB + 120].copy_from_slice(OWNER);
    disk[SB + 208..SB + 224].copy_from_slice(UUID);
    le(&mut disk, SB + 224, 0);
    le(&mut disk, SB + 228, 0x1234);
    disk[INODE..INODE + 128].fill(0);
    for (offset, value) in [(4, 18), (20, 1), (56, 0xef53), (76, 1), (96, 8)] {
        le(&mut j, DEV + offset, value);
    }
    j[DEV + 104..DEV + 120].copy_from_slice(UUID);
    for i in 0..16 {
        j[slot(i)..slot(i + 1)].copy_from_slice(&disk[log(i)..log(i) + BS]);
        disk[log(i)..log(i) + BS].fill(0);
    }
    for (offset, value) in [(16, 18), (20, 3), (28, 16)] {
        be(&mut j, HEADER + offset, value);
    }
    j[HEADER + 256..HEADER + 272].copy_from_slice(OWNER);
    if modern {
        le(&mut j, DEV + 100, 0x400);
        j[DEV + 373] = 1;
        let check = crc(!0, &j[DEV..DEV + 1020]);
        le(&mut j, DEV + 1020, check);
        be(&mut j, HEADER + 252, 0);
        let check = crc(!0, &j[HEADER..HEADER + BS]);
        be(&mut j, HEADER + 252, check);
    }
    (disk, j)
}

#[test]
fn replay_wraps_external_ring_and_preserves_both_inputs() -> io::Result<()> {
    for modern in [false, true] {
        let dir = tempfile::tempdir()?;
        let src = dir.path().join("disk");
        let journal = dir.path().join("journal");
        let dest = dir.path().join("copy");
        let (mut disk, mut j) = pair(modern);
        j[slot(8) + 111] ^= 1; // Torn, uncommitted payload.
        fs::write(&src, &disk)?;
        fs::write(&journal, &j)?;
        let cancel = Cancel::default();
        let report = rescue::filesystem::replay_external_journal(
            &src,
            &journal,
            &dest,
            BASE as u64,
            &cancel,
        )?;
        let report = serde_json::to_value(report)?;
        assert_eq!(report["filesystem"], "ext");
        assert_eq!(report["external_journal"], true);
        assert_eq!(report["transactions"], 2);
        assert_eq!(report["blocks"], 2);
        assert_eq!(report["revokes"], 1);
        assert_eq!(report["incomplete_tail"], true);
        assert_eq!(fs::read(&src)?, disk);
        assert_eq!(fs::read(&journal)?, j);
        le(&mut disk, SB + 96, 2);
        disk[block(64)..block(65)].fill(0x44);
        be(&mut disk, block(64), MAGIC);
        disk[block(66)..block(67)].fill(0x66);
        assert_eq!(fs::read(&dest)?, disk);
        // The original external log is still active. Never apply it again
        // to a copy whose needs_recovery flag was cleared.
        let again = dir.path().join("again");
        assert!(replay_external_journal(&dest, &journal, &again, BASE as u64, &cancel).is_err());
        assert!(!again.exists());
    }
    Ok(())
}

#[test]
fn replay_to_raw_disk_preserves_a_committed_superblock_update() -> io::Result<()> {
    use ewf_image::{EwfWriter, WriteCompression, WriteOptions};

    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk.E01");
    let journal = dir.path().join("journal");
    let dest = dir.path().join("copy");
    let (mut disk, mut j) = pair(false);
    // Explicit owner UUID, with a committed write to the ext superblock.
    be(&mut j, slot(4) + 12, 1);
    j[slot(4) + 20..slot(4) + 36].copy_from_slice(OWNER);
    j[slot(5)..slot(6)].copy_from_slice(&disk[SB..SB + BS]);
    le(&mut j, slot(5) + 48, 0x1234);
    fs::write(&journal, &j)?;
    let mut writer = EwfWriter::create(
        &src,
        WriteOptions {
            compression: WriteCompression::Zlib,
            ..Default::default()
        },
    )
    .map_err(io::Error::other)?;
    writer.write_all(&disk).map_err(io::Error::other)?;
    writer.finish().map_err(io::Error::other)?;
    let before = fs::read(&src)?;
    let report = replay_external_journal(&src, &journal, &dest, BASE as u64, &Cancel::default())?;
    assert_eq!((report.transactions, report.blocks), (2, 2));
    assert_eq!(fs::read(src)?, before);
    assert_eq!(fs::read(journal)?, j);
    le(&mut disk, SB + 48, 0x1234);
    le(&mut disk, SB + 96, 2);
    disk[block(64)..block(65)].fill(0x44);
    be(&mut disk, block(64), MAGIC);
    assert_eq!(fs::read(dest)?, disk);
    Ok(())
}

#[test]
fn empty_log_uses_uuid_link_with_or_without_a_device_number() -> io::Result<()> {
    for dirty in [false, true] {
        let dir = tempfile::tempdir()?;
        let src = dir.path().join("disk");
        let journal = dir.path().join("journal");
        let dest = dir.path().join("copy");
        let (mut disk, mut j) = pair(false);
        le(&mut disk, SB + 228, 0);
        if !dirty {
            le(&mut disk, SB + 96, 2);
        }
        be(&mut j, HEADER + 28, 0);
        fs::write(&src, &disk)?;
        fs::write(&journal, &j)?;
        let report =
            replay_external_journal(&src, &journal, &dest, BASE as u64, &Cancel::default())?;
        assert_eq!((report.transactions, report.blocks), (0, 0));
        assert_eq!(fs::read(&src)?, disk);
        assert_eq!(fs::read(&journal)?, j);
        le(&mut disk, SB + 96, 2);
        assert_eq!(fs::read(&dest)?, disk);
    }
    Ok(())
}

fn reject(disk: &[u8], j: &[u8]) -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk");
    let journal = dir.path().join("journal");
    let dest = dir.path().join("copy");
    fs::write(&src, disk)?;
    fs::write(&journal, j)?;
    assert!(
        replay_external_journal(&src, &journal, &dest, BASE as u64, &Cancel::default()).is_err()
    );
    assert_eq!(fs::read(src)?, disk);
    assert_eq!(fs::read(journal)?, j);
    assert_eq!(fs::read_dir(dir.path())?.count(), 2);
    Ok(())
}

#[test]
fn mismatched_external_identity_features_and_geometry_fail_closed() -> io::Result<()> {
    let (disk, j) = pair(false);
    for (at, value) in [
        (SB + 92, 0),
        (SB + 96, 2),
        (SB + 104, 0),
        (SB + 208, 0),
        (SB + 224, 8),
    ] {
        let mut changed = disk.clone();
        le(&mut changed, at, value);
        reject(&changed, &j)?;
    }
    reject(&fixture(false), &j)?;
    for (at, value) in [
        (4, 19),
        (20, 0),
        (24, 1),
        (28, 1),
        (56, 0),
        (76, 0),
        (92, 4),
        (96, 0),
        (96, 10),
        (100, 0x200),
        (104, 0),
        (336, 1),
    ] {
        let mut changed = j.clone();
        le(&mut changed, DEV + at, value);
        reject(&disk, &changed)?;
    }
    for (at, value) in [
        (0, 0),
        (4, 3),
        (12, 4096),
        (16, 17),
        (16, 19),
        (20, 1),
        (20, 2),
        (20, 4),
        (28, 2),
        (28, 18),
        (32, 5),
        (40, 0x21),
        (48, 0),
        (64, 0),
        (64, 2),
        (256, 0),
        (272, 1),
    ] {
        let mut changed = j.clone();
        be(&mut changed, HEADER + at, value);
        reject(&disk, &changed)?;
    }
    for size in [0, DEV + 512, j.len() - 1, j.len() - BS, j.len() + 512] {
        let mut changed = j.clone();
        changed.resize(size, 0);
        reject(&disk, &changed)?;
    }
    Ok(())
}

#[test]
fn malformed_external_records_and_replayed_identity_changes_are_rejected() -> io::Result<()> {
    let (disk, j) = pair(false);
    for (at, value) in [
        (slot(14) + 8, 42),   // Wrong first sequence.
        (slot(14) + 12, 129), // Outside this filesystem, inside disk.
        (slot(14) + 16, 11),  // No UUID to inherit on the first tag.
        (slot(14) + 20, 1),   // Foreign UUID.
        (slot(3) + 16, 129),  // Out-of-bounds revoke.
    ] {
        let mut changed = j.clone();
        be(&mut changed, at, value);
        reject(&disk, &changed)?;
    }
    let mut changed = j;
    be(&mut changed, slot(4) + 12, 1);
    changed[slot(5)..slot(6)].copy_from_slice(&disk[SB..SB + BS]);
    changed[slot(5) + 208] ^= 1;
    reject(&disk, &changed)?;
    let (disk, j) = pair(true);
    for at in [
        DEV,
        HEADER,
        slot(14),
        slot(15),
        slot(1),
        slot(2),
        slot(3),
        slot(6),
    ] {
        let mut changed = j.clone();
        changed[at + 400] ^= 1;
        reject(&disk, &changed)?;
    }
    Ok(())
}

#[test]
fn external_replay_never_overwrites_and_obeys_cancellation() -> io::Result<()> {
    let (disk, j) = pair(true);
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk");
    let journal = dir.path().join("journal");
    let dest = dir.path().join("copy");
    let other = dir.path().join("existing");
    fs::write(&src, &disk)?;
    fs::write(&journal, &j)?;
    fs::write(&other, b"keep")?;
    let cancel = Cancel::default();
    let base = BASE as u64;
    for path in [&src, &journal, &other] {
        assert!(replay_external_journal(&src, &journal, path, base, &cancel).is_err());
    }
    assert!(rescue::ext::replay_journal(&src, &dest, base, &cancel).is_err());
    assert!(replay_external_journal(&src, dir.path(), &dest, base, &cancel).is_err());
    assert!(replay_external_journal(&src, &src, &dest, base, &cancel).is_err());
    cancel.cancel();
    assert!(replay_external_journal(&src, &journal, &dest, base, &cancel).is_err());
    assert_eq!(fs::read(&src)?, disk);
    assert_eq!(fs::read(&journal)?, j);
    assert_eq!(fs::read(&other)?, b"keep");
    assert_eq!(fs::read_dir(dir.path())?.count(), 3);
    Ok(())
}

// e2fsprogs can create journal_dev on a regular file. Its -J device=
// attachment step requires a block device, so set only the registration
// fields here. debugfs writes the log itself, including checksums.
pub(super) fn prepare(dir: &std::path::Path, bs: usize, open: &str) -> io::Result<String> {
    use std::{
        io::{Read, Seek, SeekFrom, Write},
        process::Command,
    };
    const ID: &str = "8149f640-9a8c-46af-84f2-f0e1b03b2590";
    let features = if bs == 4096 {
        "journal_dev,metadata_csum"
    } else {
        "journal_dev"
    };
    assert!(
        Command::new("mke2fs")
            .current_dir(dir)
            .args([
                "-q",
                "-F",
                "-b",
                &bs.to_string(),
                "-O",
                features,
                "-U",
                ID,
                "journal.img",
                "16M"
            ])
            .status()?
            .success()
    );
    let mut disk = fs::File::open(dir.join("disk.img"))?;
    let mut uuid = [0; 16];
    disk.seek(SeekFrom::Start(1024 + 104))?;
    disk.read_exact(&mut uuid)?;
    let mut journal = fs::OpenOptions::new()
        .write(true)
        .open(dir.join("journal.img"))?;
    let header = bs.max(2048) as u64;
    journal.seek(SeekFrom::Start(header + 64))?;
    journal.write_all(&1u32.to_be_bytes())?;
    journal.seek(SeekFrom::Start(header + 256))?;
    journal.write_all(&uuid)?;
    Ok(format!(
        "set_super_value journal_uuid {ID}\nset_super_value journal_dev 1\nfeature has_journal\n{open} -f journal.img"
    ))
}

#[test]
fn selected_ext_replay_bounds_the_volume_but_keeps_the_whole_disk() -> io::Result<()> {
    use rescue::{disk::inspect_scoped, filesystem::replay_selected};
    for external in [false, true] {
        let dir = tempfile::tempdir()?;
        let src = dir.path().join("disk");
        let journal = dir.path().join("journal");
        let dest = dir.path().join("copy");
        let (mut disk, raw) = pair(true);
        let other = if external {
            fs::write(&journal, &raw)?;
            Some(journal.as_path())
        } else {
            disk = fixture(true);
            None
        };
        let cancel = Cancel::default();
        disk[..512].fill(0);
        disk[450] = 0x83;
        disk[510..512].copy_from_slice(&[0x55, 0xaa]);
        le(&mut disk, 454, (BASE / 512) as u32);
        for blocks in [1, 128, 129] {
            le(&mut disk, 458, (blocks * BS / 512) as u32);
            fs::write(&src, &disk)?;
            let (_, scopes) = inspect_scoped(&src, 512, false, &cancel)?;
            assert_eq!(scopes.len(), 1);
            let result = replay_selected(&src, other, &dest, &scopes[0], &cancel);
            if blocks < 129 {
                assert!(result.is_err());
                assert!(!dest.exists());
            } else {
                result?;
                let saved = fs::read(&dest)?;
                assert_eq!(&saved[..BASE], &disk[..BASE]);
                assert_eq!(&saved[block(129)..], &disk[block(129)..]);
                assert_eq!(saved[block(66)], 0x66);
                let replaced = dir.path().join("another-disk");
                // A different image size is observable even on coarse timestamp filesystems.
                fs::write(&replaced, &disk[..block(129)])?;
                let stale = dir.path().join("stale");
                assert!(replay_selected(&replaced, other, &stale, &scopes[0], &cancel).is_err());
                assert!(!stale.exists());
            }
            assert_eq!(fs::read(&src)?, disk);
        }
    }
    Ok(())
}
