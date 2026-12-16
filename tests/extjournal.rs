//! Portable circular-log fixtures plus an opt-in comparison against e2fsck.
use ewf_image::{EwfWriter, WriteCompression, WriteOptions};
use rescue::{
    Cancel,
    ext::{recover, replay_journal},
};
use std::{fs, io, process::Command};

#[path = "extjournal/external.rs"]
mod external;

const BASE: usize = 4096;
const BS: usize = 1024;
const MAGIC: u32 = 0xc03b3998;
const UUID: &[u8; 16] = b"journal-test-uid";
const fn block(i: usize) -> usize {
    BASE + BS * i
}
// Direct blocks 20..31. The final four pointers live in indirect block 33.
const fn log(i: usize) -> usize {
    block(if i < 12 { 20 + i } else { 22 + i })
}
const SB: usize = block(1);
const INODE: usize = block(5) + 7 * 128;
const J: usize = log(0);

fn le(image: &mut [u8], at: usize, value: u32) {
    image[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn be(image: &mut [u8], at: usize, value: u32) {
    image[at..at + 4].copy_from_slice(&value.to_be_bytes());
}
fn crc(mut value: u32, data: &[u8]) -> u32 {
    for &byte in data {
        value ^= u32::from(byte);
        for _ in 0..8 {
            value = (value >> 1) ^ if value & 1 == 1 { 0x82f63b78 } else { 0 };
        }
    }
    value
}
fn seal(image: &mut [u8], i: usize, field: usize, seed: u32) {
    be(image, log(i) + field, 0);
    let sum = crc(seed, &image[log(i)..log(i) + BS]);
    be(image, log(i) + field, sum);
}

// Cross both the physical end of the journal and the 32-bit sequence wrap.
// The last transaction lacks a matching commit and must have no effects.
fn fixture(modern: bool) -> Vec<u8> {
    let mut b = vec![0; block(130)];
    b[..BASE].fill(0x97);
    b[block(129)..].fill(0x23);
    for (offset, value) in [
        (0, 16),
        (4, 129),
        (20, 1),
        (32, 128),
        (36, 128),
        (40, 16),
        (56, 0xef53),
        (76, 1),
        (84, 11),
        (88, 128),
        (92, 4),
        (96, 6),
        (224, 8),
    ] {
        le(&mut b, SB + offset, value);
    }
    b[SB + 104..SB + 120].copy_from_slice(UUID);
    for (offset, value) in [(0, 3), (4, 4), (8, 5)] {
        le(&mut b, block(2) + offset, value);
    }
    b[block(3)..block(3) + 16].fill(0xff);
    b[block(4)] = 0xff;
    for (offset, value) in [
        (0, 0x8180),
        (4, 16 * 1024),
        (24, 1 << 16),
        (28, 34),
        (88, 33),
    ] {
        le(&mut b, INODE + offset, value);
    }
    for i in 0..16 {
        let at = if i < 12 {
            INODE + 40 + 4 * i
        } else {
            block(33) + 4 * (i - 12)
        };
        le(&mut b, at, ((log(i) - BASE) / BS) as u32);
    }
    let features = if modern { 0x13 } else { 1 };
    for (offset, value) in [
        (0, MAGIC),
        (4, 4),
        (12, 1024),
        (16, 16),
        (20, 1),
        (24, u32::MAX),
        (28, 14),
        (40, features),
        (64, 1),
    ] {
        be(&mut b, J + offset, value);
    }
    b[J + 48..J + 64].copy_from_slice(UUID);
    let seed = crc(!0, UUID);
    if modern {
        b[J + 80] = 4;
        seal(&mut b, 0, 252, !0);
    }
    for (i, kind, seq) in [
        (14, 1, u32::MAX),
        (2, 2, u32::MAX),
        (3, 5, 0),
        (4, 1, 0),
        (6, 2, 0),
        (7, 1, 1),
        (9, 5, 1),
        (10, 2, 2),
    ] {
        be(&mut b, log(i), MAGIC);
        be(&mut b, log(i) + 4, kind);
        be(&mut b, log(i) + 8, seq);
    }
    for (i, byte) in [(15, 0x44), (1, 0x55), (5, 0x66), (8, 0x77)] {
        b[log(i)..log(i) + BS].fill(byte);
    }
    be(&mut b, log(15), 0);
    let tag_size = if modern { 16 } else { 8 };
    for (i, offset, target, flags, data) in [
        (14, 12, 64, 1, 15),
        (14, 12 + tag_size + 16, 65, 10, 1),
        (4, 12, 66, 8, 5),
        (7, 12, 64, 8, 8),
    ] {
        let at = log(i) + offset;
        be(&mut b, at, target);
        be(&mut b, at + 4, flags);
        if flags & 2 == 0 {
            b[at + tag_size..at + tag_size + 16].copy_from_slice(UUID);
        }
        if modern {
            let start = crc(seed, &b[log(i) + 8..log(i) + 12]);
            let sum = crc(start, &b[log(data)..log(data) + BS]);
            be(&mut b, at + 12, sum);
        }
    }
    for (i, target) in [(3, 65), (9, 66)] {
        let end = if modern { 24 } else { 20 };
        be(&mut b, log(i) + 12, end);
        be(&mut b, log(i) + end as usize - 4, target);
    }
    if modern {
        for i in [14, 3, 4, 7, 9] {
            seal(&mut b, i, BS - 4, seed);
        }
        for i in [2, 6, 10] {
            seal(&mut b, i, 16, seed);
        }
    }
    b
}

fn result(mut b: Vec<u8>, modern: bool) -> Vec<u8> {
    b[block(64)..block(65)].fill(0x44);
    be(&mut b, block(64), MAGIC);
    b[block(66)..block(67)].fill(0x66);
    le(&mut b, SB + 96, 2);
    be(&mut b, J + 24, 2);
    be(&mut b, J + 28, 0);
    if modern {
        seal(&mut b, 0, 252, !0);
    }
    b
}

#[test]
fn wraparound_escape_revocation_and_incomplete_tail() -> io::Result<()> {
    for modern in [false, true] {
        let dir = tempfile::tempdir()?;
        let src = dir.path().join("source");
        let dest = dir.path().join("copy");
        let again = dir.path().join("clean");
        let mut bytes = fixture(modern);
        bytes[log(8) + 100] ^= 1; // Torn data in an uncommitted transaction.
        fs::write(&src, &bytes)?;
        let cancel = Cancel::default();
        let report = replay_journal(&src, &dest, BASE as u64, &cancel)?;
        assert_eq!(
            (report.transactions, report.blocks, report.revokes),
            (2, 2, 1)
        );
        assert!(report.incomplete_tail);
        assert_eq!(report.first_sequence, u32::MAX);
        assert_eq!(fs::read(&src)?, bytes);
        let expected = result(bytes, modern);
        assert_eq!(fs::read(&dest)?, expected);
        let clean = replay_journal(&dest, &again, BASE as u64, &cancel)?;
        assert_eq!((clean.transactions, clean.blocks), (0, 0));
        assert_eq!(fs::read(again)?, expected);
    }
    Ok(())
}

#[test]
fn later_commit_can_reuse_a_revoked_block() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("source");
    let dest = dir.path().join("copy");
    let mut b = fixture(false);
    be(&mut b, log(7) + 12, 65);
    be(&mut b, log(10) + 8, 1);
    fs::write(&src, &b)?;
    let report = replay_journal(&src, &dest, BASE as u64, &Cancel::default())?;
    assert_eq!(
        (report.transactions, report.blocks, report.revokes),
        (3, 2, 2)
    );
    assert!(!report.incomplete_tail);
    let bytes = fs::read(dest)?;
    assert_eq!(&bytes[block(65)..block(66)], &[0x77; BS]);
    assert_eq!(&bytes[block(66)..block(67)], &[0; BS]);
    Ok(())
}

#[test]
fn classic_jbd_superblock_update_survives_journal_reset() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("source");
    let dest = dir.path().join("copy");
    let mut b = fixture(false);
    be(&mut b, J + 4, 3); // Version 1 lacks the JBD2 feature fields.
    b[J + 36..J + BS].fill(0);
    be(&mut b, log(3), 0); // End before the first revoke record.
    be(&mut b, log(14) + 36, 1);
    b.copy_within(SB..SB + BS, log(1));
    le(&mut b, log(1) + 48, 0x1234);
    fs::write(&src, &b)?;
    let report = replay_journal(&src, &dest, BASE as u64, &Cancel::default())?;
    assert_eq!(
        (report.transactions, report.blocks, report.revokes),
        (1, 2, 0)
    );
    let actual = fs::read(&dest)?;
    assert_eq!(&actual[SB + 48..SB + 52], &0x1234u32.to_le_bytes());
    assert_eq!(actual[SB + 96], 2);
    assert_eq!(&actual[J + 28..J + 32], &[0; 4]);
    Ok(())
}

#[test]
fn ewf_input_produces_a_whole_raw_disk() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("source.E01");
    let dest = dir.path().join("copy.img");
    let bytes = fixture(true);
    let opts = WriteOptions {
        compression: WriteCompression::Zlib,
        ..Default::default()
    };
    let mut writer = EwfWriter::create(&src, opts).map_err(io::Error::other)?;
    writer.write_all(&bytes).map_err(io::Error::other)?;
    writer.finish().map_err(io::Error::other)?;
    let source = fs::read(&src)?;
    replay_journal(&src, &dest, BASE as u64, &Cancel::default())?;
    assert_eq!(fs::read(&dest)?, result(bytes, true));
    assert_eq!(fs::read(&src)?, source);
    Ok(())
}

fn rejects(bytes: Vec<u8>) -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("source");
    let dest = dir.path().join("copy");
    fs::write(&src, &bytes)?;
    assert!(replay_journal(&src, &dest, BASE as u64, &Cancel::default()).is_err());
    assert_eq!(fs::read(&src)?, bytes);
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
fn active_log_must_start_with_the_advertised_transaction() -> io::Result<()> {
    for modern in [true, false] {
        for offset in [0, 8] {
            let mut b = fixture(modern);
            b[log(14) + offset] ^= 1;
            rejects(b)?;
        }
    }
    let mut b = fixture(true);
    // A valid, stale descriptor still cannot anchor an active log.
    be(&mut b, log(14) + 8, 1);
    seal(&mut b, 14, BS - 4, crc(!0, UUID));
    rejects(b)
}

#[test]
fn damaged_control_headers_cannot_truncate_a_checksummed_log() -> io::Result<()> {
    for i in [2, 3, 4, 6] {
        for offset in [0, 8] {
            let mut b = fixture(true);
            b[log(i) + offset] ^= 1;
            rejects(b)?;
        }
    }
    Ok(())
}

#[test]
fn initial_uncommitted_transaction_has_no_effect_on_targets() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("source");
    let dest = dir.path().join("copy");
    let mut b = fixture(true);
    // Valid descriptor and payloads, followed by an unwritten commit slot.
    b[log(2)..log(2) + BS].fill(0);
    fs::write(&src, &b)?;
    let report = replay_journal(&src, &dest, BASE as u64, &Cancel::default())?;
    assert_eq!((report.transactions, report.blocks), (0, 0));
    assert!(report.incomplete_tail);
    assert_eq!(fs::read(&src)?, b);
    let actual = fs::read(dest)?;
    assert_eq!(&actual[block(64)..block(67)], &b[block(64)..block(67)]);
    Ok(())
}

#[test]
fn damaged_checksums_discard_the_entire_staged_image() -> io::Result<()> {
    for i in [0, 14, 15, 1, 2, 3, 4, 5, 6] {
        let mut b = fixture(true);
        b[log(i) + 100] ^= 1;
        rejects(b)?;
    }
    let mut b = fixture(true);
    be(&mut b, log(14) + 20, 1); // High destination word outside this volume.
    seal(&mut b, 14, BS - 4, crc(!0, UUID));
    rejects(b)
}

#[test]
fn malformed_or_unsupported_journal_cannot_publish() -> io::Result<()> {
    for (at, value) in [
        (J, 0),
        (J + 12, 2048),
        (J + 16, 17),
        (J + 20, 0),
        (J + 28, 16),
        (J + 40, 0x21),
        (J + 64, 2),
        (log(14) + 12, 129), // Outside the volume, inside disk.
        (log(14) + 12, 20),
        (log(14) + 12, 33),
        (log(14) + 12, 0), // Log, mapping, boot.
        (log(14) + 16, 4),
        (log(14) + 20, 1),
        (log(3) + 12, 17),
        (log(3) + 12, u32::MAX),
        (log(3) + 16, 200),
        (log(4) + 12, 1), // Payload would replace the superblock with garbage.
        (log(4) + 12, 5), // Would break the journal inode during replay.
    ] {
        let mut b = fixture(false);
        be(&mut b, at, value);
        rejects(b)?;
    }
    for (at, value) in [
        (SB + 92, 0),
        (SB + 96, 2),
        (SB + 224, 0),
        (SB + 228, 1),
        (block(4), 0),
        (INODE + 40, 0),
        (block(33), 20),
    ] {
        let mut b = fixture(false);
        le(&mut b, at, value);
        rejects(b)?;
    }
    Ok(())
}

#[test]
fn existing_destination_cancel_and_reserved_inode_are_safe() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("source");
    let dest = dir.path().join("copy");
    let other = dir.path().join("other");
    let bytes = fixture(false);
    fs::write(&src, &bytes)?;
    fs::write(&dest, b"keep")?;
    let cancel = Cancel::default();
    assert!(recover(&src, BASE as u64, 8, &other, &cancel).is_err());
    assert!(replay_journal(&src, &src, BASE as u64, &cancel).is_err());
    assert!(replay_journal(&src, &dest, BASE as u64, &cancel).is_err());
    assert!(replay_journal(&src, &other, u64::MAX, &cancel).is_err());
    cancel.cancel();
    assert!(replay_journal(&src, &other, BASE as u64, &cancel).is_err());
    assert_eq!(fs::read(&src)?, bytes);
    assert_eq!(fs::read(&dest)?, b"keep");
    assert_eq!(fs::read_dir(dir.path())?.count(), 2);
    Ok(())
}

#[test]
#[ignore = "requires mke2fs, debugfs and e2fsck"]
fn native_journals_match_e2fsck() -> io::Result<()> {
    compare_native_journals(false)?;
    compare_native_journals(true)
}

fn compare_native_journals(external: bool) -> io::Result<()> {
    for (kind, bs, options, open) in [
        ("ext3", 1024, "", "journal_open"),
        (
            "ext3",
            if external { 2048 } else { 1024 },
            "",
            "journal_open -c",
        ),
        ("ext4", 1024, "^64bit", "journal_open -c -v 2"),
        ("ext4", 4096, "64bit", "journal_open -c -v 2"),
        ("ext4", 1024, "^64bit", "journal_open -c -v 3"),
        ("ext4", 4096, "64bit", "journal_open -c -v 3"),
    ] {
        let dir = tempfile::tempdir()?;
        let p = dir.path();
        let mut mk = Command::new("mke2fs");
        mk.current_dir(p)
            .args(["-t", kind, "-q", "-F", "-b", &bs.to_string()]);
        // mkfs.ext3 can force an internal journal even with ^has_journal.
        // Use mke2fs -t explicitly to honor the feature selection.
        let features = match (external, options) {
            (true, "") => "^has_journal".to_string(),
            (true, other) => format!("^has_journal,{other}"),
            (false, other) => other.to_string(),
        };
        if !features.is_empty() {
            mk.args(["-O", &features]);
        }
        assert!(mk.args(["disk.img", "32M"]).status()?.success());
        fs::write(p.join("blocks"), [vec![0x37; bs], vec![0x38; bs]].concat())?;
        // The debugfs v1 writer includes revokes in its CRC, while the
        // kernel and e2fsck omit them. Use a data-only second record there.
        let v1 = open == "journal_open -c";
        let revoke = if v1 { "" } else { " -r 7001" };
        let open = if external {
            external::prepare(p, bs, open)?
        } else {
            open.to_string()
        };
        // Reopen to recalculate the next free slot. Otherwise debugfs
        // 1.47.2 can overwrite the commit after a revoke record.
        let tail = if external {
            "journal_close\njournal_open -f journal.img\njournal_write -c -b 7003 -r 7000 blocks\n"
        } else {
            ""
        };
        fs::write(
            p.join("commands"),
            format!(
                "{open}\njournal_write -b 7000,7001 blocks\njournal_write -b 7002{revoke} blocks\n{tail}journal_close\n"
            ),
        )?;
        assert!(
            Command::new("debugfs")
                .current_dir(p)
                .args(["-w", "-f", "commands", "disk.img"])
                .status()?
                .success()
        );
        let src = p.join("disk.img");
        let dest = p.join("copy.img");
        let reference = p.join("reference.img");
        fs::copy(&src, &reference)?;
        let mut check = Command::new("e2fsck");
        check.args(["-y", "-E", "journal_only"]);
        let report = if external {
            let journal = p.join("journal.img");
            let journal_copy = p.join("reference.journal");
            fs::copy(&journal, &journal_copy)?;
            let report =
                rescue::ext::replay_external_journal(&src, &journal, &dest, 0, &Cancel::default())?;
            assert!(fs::read(&src)? == fs::read(&reference)?);
            assert!(fs::read(&journal)? == fs::read(&journal_copy)?);
            check.arg("-j").arg(journal_copy);
            report
        } else {
            replay_journal(&src, &dest, 0, &Cancel::default())?
        };
        assert_eq!(report.external_journal, external);
        assert_eq!(report.incomplete_tail, external);
        assert_eq!(report.transactions, 2);
        assert_eq!(report.revokes, u64::from(!v1));
        assert_eq!(report.blocks, if v1 { 3 } else { 2 });
        assert!(check.arg(&reference).status()?.success());
        let ours = fs::read(&dest)?;
        let theirs = fs::read(&reference)?;
        assert_eq!(&ours[7000 * bs..7001 * bs], &[0x37; 4096][..bs]);
        assert_eq!(&ours[7002 * bs..7003 * bs], &[0x37; 4096][..bs]);
        assert_eq!(ours[7001 * bs], if v1 { 0x38 } else { 0 });
        assert_eq!(ours[1024 + 96] & 4, 0);
        assert_eq!(&ours[1024 + 96..1024 + 120], &theirs[1024 + 96..1024 + 120]);
        let sb = &ours[1024..2048];
        let read_only = u32::from_le_bytes(sb[100..104].try_into().unwrap());
        if read_only & 0x400 != 0 {
            assert_eq!(crc(!0, &sb[..1020]).to_le_bytes(), sb[1020..]);
        }
        if external {
            assert_eq!(
                &ours[1024 + 208..1024 + 232],
                &fs::read(&src)?[1024 + 208..1024 + 232]
            );
        }
        // e2fsck can also update the superblock's write time, lifetime
        // write counter and checksum. Compare all other blocks verbatim.
        assert!(ours[..1024] == theirs[..1024] && ours[2048..] == theirs[2048..]);
    }
    Ok(())
}

#[test]
fn automatic_dispatch_to_ext_replay() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let image = dir.path().join("original.img");
    let dst = dir.path().join("applied.img");
    let b = fixture(true);
    fs::write(&image, &b)?;
    let report = rescue::filesystem::replay_journal(&image, &dst, BASE as u64, &Cancel::default())?;
    let json = serde_json::to_value(report)?;
    assert_eq!(json["filesystem"], "ext");
    assert!(json.get("external_journal").is_none());
    assert_eq!(fs::read(&image)?, b);
    assert_eq!(fs::read(dst)?, result(b, true));
    Ok(())
}
