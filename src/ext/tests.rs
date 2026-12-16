//! Tiny two-group filesystems, embedded at a nonzero disk offset. No mount,
//! root access, loop device or external filesystem utilities required.
use super::*;
use std::fs;

const BASE: u64 = 4096;
const BS: usize = 1024;
const fn block(n: usize) -> usize {
    BASE as usize + n * BS
}

const SB: usize = block(1);
const ROOT: usize = block(5) + 128;
const DIR: usize = block(69);
const LIVE: usize = DIR + 128;
const GONE: usize = LIVE + 128;
const LOST: usize = GONE + 128;

fn put16(image: &mut [u8], pos: usize, n: u16) {
    image[pos..pos + 2].copy_from_slice(&n.to_le_bytes());
}

fn put32(image: &mut [u8], pos: usize, n: u32) {
    image[pos..pos + 4].copy_from_slice(&n.to_le_bytes());
}

fn dirent(image: &mut [u8], pos: usize, id: u32, size: u16, name: &[u8]) {
    put32(image, pos, id);
    put16(image, pos + 4, size);
    image[pos + 6] = name.len() as u8;
    image[pos + 8..pos + 8 + name.len()].copy_from_slice(name);
}

fn fixture() -> Vec<u8> {
    let mut img = vec![0u8; block(129)];
    for (pos, n) in [
        (0, 32),
        (4, 129),
        (20, 1),
        (32, 64),
        (36, 64),
        (40, 16),
        (76, 1),
        (84, 11),
        (96, 2),
    ] {
        put32(&mut img, SB + pos, n);
    }
    put16(&mut img, SB + 56, 0xef53);
    put16(&mut img, SB + 88, 128);
    for (i, pointer) in [(0, 3), (4, 4), (8, 5), (32, 67), (36, 68), (40, 69)] {
        put32(&mut img, block(2) + i, pointer);
    }
    img[block(3)] = 0xff;
    img[block(4)] = 0xff;
    img[block(67)] = 0x7f;
    img[block(68)] = 3;
    for (pos, data, id, parent) in [(ROOT, 7, 2, 2), (DIR, 71, 17, 2)] {
        put16(&mut img, pos, 0x41ed);
        put32(&mut img, pos + 4, BS as u32);
        put16(&mut img, pos + 26, 2);
        put32(&mut img, pos + 28, 2);
        put32(&mut img, pos + 40, data as u32);
        dirent(&mut img, block(data), id, 12, b".");
        dirent(&mut img, block(data) + 12, parent, 12, b"..");
    }
    dirent(&mut img, block(7) + 24, 17, 1000, b"nested");
    dirent(&mut img, block(71) + 24, 18, 1000, b"live");
    // The deleted name survives in the previous entry's slack.
    dirent(&mut img, block(71) + 36, 19, 988, b"gone");
    for (pos, len, data, sectors) in [
        (LIVE, 5, 8, 2),
        (GONE, 13 * 1024 + 3, 9, 10),
        (LOST, 1, 12, 2),
    ] {
        put16(&mut img, pos, 0x81a4);
        put32(&mut img, pos + 4, len);
        put32(&mut img, pos + 28, sectors);
        put32(&mut img, pos + 40, data);
        if pos == LIVE {
            put16(&mut img, pos + 26, 1);
        } else {
            put32(&mut img, pos + 20, 1700000000);
        }
    }
    put32(&mut img, GONE + 40 + 11 * 4, 72);
    put32(&mut img, GONE + 40 + 12 * 4, 10);
    put32(&mut img, block(10), 73);
    put32(&mut img, block(10) + 4, 11);
    img[block(8)..block(8) + 5].copy_from_slice(b"hello");
    for n in [9, 72, 73, 11, 12] {
        img[block(n)..block(n + 1)].fill(n as u8);
    }
    img
}

fn extent_fixture() -> Vec<u8> {
    let mut img = fixture();
    put32(&mut img, SB + 96, 0x42);
    put32(&mut img, LIVE + 32, 0x80000);
    put32(&mut img, LIVE + 4, 4 * 1024 + 7);
    put32(&mut img, LIVE + 28, 10);
    // Block 13 holds the extent leaf, blocks 14 and 15 are a two-block
    // initialized run. Block 74 is unwritten despite its nonzero disk bytes.
    img[block(3) + 1] = 0b01110000;
    img[block(67) + 1] = 2;
    for (pos, count, capacity, depth) in [(LIVE + 40, 1, 4, 1), (block(13), 3, 84, 0)] {
        put16(&mut img, pos, 0xf30a);
        put16(&mut img, pos + 2, count);
        put16(&mut img, pos + 4, capacity);
        put16(&mut img, pos + 6, depth);
    }
    put32(&mut img, LIVE + 40 + 16, 13);
    for (i, logical, count, physical) in [(1, 0, 2, 14), (2, 2, 32769, 74), (3, 4, 1, 8)] {
        let pos = block(13) + i * 12;
        put32(&mut img, pos, logical);
        put16(&mut img, pos + 4, count);
        put32(&mut img, pos + 8, physical);
    }
    img[block(14)..block(16)].fill(77);
    img[block(74)..block(75)].fill(42);
    img
}

fn entries(path: &Path) -> io::Result<Vec<Entry>> {
    let mut result = vec![];
    list(path, BASE, &Cancel::default(), |e| result.push(e))?;
    Ok(result)
}

#[test]
fn nested_and_unnamed_deletions_fragmented_across_groups() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("image");
    let out = tmp.path().join("copy");
    let img = fixture();
    fs::write(&path, &img).unwrap();
    let items = entries(&path).unwrap();
    assert_eq!(items.len(), 4);
    assert_eq!(items[0].path, "/nested");
    assert!(items[0].directory && !items[0].recoverable);
    assert_eq!(items[1].path, "/nested/live");
    assert_eq!(items[2].path, "/nested/gone");
    assert_eq!(items[3].path, "/#deleted/20");
    assert!(items[1..].iter().all(|e| e.recoverable));
    assert!(items[2..].iter().all(|e| e.deleted));
    let mut expected = vec![0; 13 * BS + 3];
    expected[..BS].fill(9);
    expected[11 * BS..12 * BS].fill(72);
    expected[12 * BS..13 * BS].fill(73);
    expected[13 * BS..].fill(11);
    let digest = recover(&path, BASE, items[2].id, &out, &Cancel::default()).unwrap();
    assert_eq!(digest, format!("{:x}", Sha256::digest(&expected)));
    assert_eq!(fs::read(&out).unwrap(), expected);
    assert!(recover(&path, BASE, 18, &out, &Cancel::default()).is_err());
    assert_eq!(fs::read(&out).unwrap(), expected);
    assert_eq!(fs::read(&path).unwrap(), img);
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
}

#[test]
fn extents_are_ordered_and_unwritten_data_is_zeroed() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("disk");
    let out = tmp.path().join("copy");
    fs::write(&path, extent_fixture()).unwrap();
    let mut expected = vec![0u8; 4 * BS + 7];
    expected[..2 * BS].fill(77);
    expected[4 * BS..4 * BS + 5].copy_from_slice(b"hello");
    assert!(entries(&path).unwrap()[1].recoverable);
    let digest = recover(&path, BASE, 18, &out, &Cancel::default()).unwrap();
    assert_eq!(digest, format!("{:x}", Sha256::digest(&expected)));
    assert_eq!(fs::read(&out).unwrap(), expected);
}

#[test]
fn allocation_reuse_or_truncated_mapping_prevents_export() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("disk");
    let out = tmp.path().join("copy");
    for (at, n) in [
        (block(3) + 1, 2),  // reallocated indirect metadata
        (block(67) + 1, 1), // reallocated data
        (block(10), 9),     // alias another data block
        (block(10), 10),    // alias the indirect block
        (block(10), 0),     // erased pointer
        (GONE + 4, 0),      // erased length
        (GONE + 40, 250),   // outside image
        (GONE + 40, 66),    // backup descriptor table
    ] {
        let mut img = fixture();
        put32(&mut img, at, n);
        fs::write(&path, img).unwrap();
        assert!(!entries(&path).unwrap()[2].recoverable);
        assert!(recover(&path, BASE, 19, &out, &Cancel::default()).is_err());
        assert!(!out.exists());
    }
}

#[test]
fn bad_extent_lengths_depth_aliases_and_bounds_are_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("disk");
    let out = tmp.path().join("copy");
    for (offset, n) in [
        (LIVE + 46, 6),
        (block(13) + 2, 85),
        (block(13) + 16, 0),
        (block(13) + 24, 1),
        (block(13) + 44, 14),
        (block(13) + 44, 13),
        (block(13) + 44, 128),
        (block(13) + 44, 69),
    ] {
        let mut img = extent_fixture();
        put16(&mut img, offset, n);
        fs::write(&path, img).unwrap();
        assert!(!entries(&path).unwrap()[1].recoverable);
        assert!(recover(&path, BASE, 18, &out, &Cancel::default()).is_err());
        assert!(!out.exists());
    }
}

#[test]
fn no_stale_binding_to_allocated_inodes_and_no_directory_cycles() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("disk");
    let mut img = fixture();
    put32(&mut img, block(71) + 36, 18);
    fs::write(&path, &img).unwrap();
    let items = entries(&path).unwrap();
    assert_eq!(items.iter().filter(|e| e.id == 18).count(), 1);
    assert_eq!(items[2].path, "/#deleted/19");
    for (pos, value) in [
        (block(71) + 24, 2),
        (block(7) + 4, 0),
        (SB + 32, 0),
        (SB + 24, 63),
        (SB + 96, 0x1000),
        (SB + 100, 0x200),
        (block(2) + 8, 3),
    ] {
        let mut broken = img.clone();
        put32(&mut broken, pos, value);
        fs::write(&path, broken).unwrap();
        assert!(entries(&path).is_err());
    }
}

#[test]
fn rejects_bad_ids_ranges_and_cancellation_without_leaving_a_file() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("disk");
    let out = tmp.path().join("copy");
    fs::write(&path, fixture()).unwrap();
    let cancel = Cancel::default();
    for id in [0, 1, 2, 8, 17, 33, u64::MAX] {
        assert!(recover(&path, BASE, id, &out, &cancel).is_err());
    }
    assert!(list(&path, u64::MAX, &cancel, |_| {}).is_err());
    assert!(list(&path, BASE, &cancel, |_| cancel.cancel()).is_err());
    assert!(recover(&path, BASE, 18, &out, &cancel).is_err());
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    assert_eq!(!volume::crc32c(!0, b"123456789"), 0xe3069283);
}

#[test]
fn verifies_superblock_descriptor_bitmap_inode_directory_and_extent_checksums() {
    use volume::crc32c;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("disk");
    let mut img = extent_fixture();
    put32(&mut img, SB + 100, 0x400);
    img[SB + 373] = 1;
    let seed = crc32c(!0, &img[SB + 104..SB + 120]);
    let sum = crc32c(!0, &img[SB..SB + 1020]);
    put32(&mut img, SB + 1020, sum);
    for g in 0usize..2 {
        let desc = block(2) + 32 * g;
        for (bitmaps, offset, len) in [(3, 24, 8), (4, 26, 2)] {
            let pos = block(bitmaps + g * 64);
            let sum = crc32c(seed, &img[pos..pos + len]);
            put16(&mut img, desc + offset, sum as u16);
        }
        let sum = crc32c(
            crc32c(seed, &(g as u32).to_le_bytes()),
            &img[desc..desc + 32],
        );
        put16(&mut img, desc + 30, sum as u16);
    }
    for (id, inode) in [(2u32, ROOT), (17, DIR), (18, LIVE), (19, GONE), (20, LOST)] {
        let file_seed = crc32c(crc32c(seed, &id.to_le_bytes()), &[0; 4]);
        let sum = crc32c(file_seed, &img[inode..inode + 128]);
        put16(&mut img, inode + 124, sum as u16);
        if id == 18 {
            let sum = crc32c(file_seed, &img[block(13)..block(14) - 4]);
            put32(&mut img, block(14) - 4, sum);
        }
        if id == 2 || id == 17 {
            let pos = if id == 2 { block(7) } else { block(71) };
            put16(&mut img, pos + 28, 988);
            if id == 17 {
                put16(&mut img, pos + 40, 976);
            }
            let tail = pos + BS - 12;
            img[tail..tail + 8].copy_from_slice(&[0, 0, 0, 0, 12, 0, 0, 0xde]);
            let sum = crc32c(file_seed, &img[pos..tail]);
            put32(&mut img, tail + 8, sum);
        }
    }
    fs::write(&path, &img).unwrap();
    assert!(entries(&path).unwrap()[1].recoverable);
    for pos in [SB + 44, block(2) + 13, block(3), LIVE + 12, block(7) + 35] {
        let mut broken = img.clone();
        broken[pos] ^= 1;
        fs::write(&path, broken).unwrap();
        assert!(entries(&path).is_err());
    }
    img[block(13) + 78] = 1;
    fs::write(&path, img).unwrap();
    assert!(!entries(&path).unwrap()[1].recoverable);
    assert!(
        recover(
            &path,
            BASE,
            18,
            &tmp.path().join("copy"),
            &Cancel::default()
        )
        .is_err()
    );
}

#[test]
fn inline_file_continues_in_a_bounded_system_data_attribute() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("disk");
    let out = tmp.path().join("out");
    let mut img = fixture();
    // Enlarge inode records to 256 bytes and move both tables clear of data.
    put16(&mut img, SB + 88, 256);
    put32(&mut img, SB + 96, 0x8002);
    put32(&mut img, block(2) + 8, 20);
    put32(&mut img, block(2) + 40, 80);
    for (from, to) in [
        (ROOT, block(20) + 256),
        (DIR, block(80)),
        (LIVE, block(80) + 256),
        (GONE, block(80) + 512),
        (LOST, block(80) + 768),
    ] {
        img.copy_within(from..from + 128, to);
    }
    let inode = block(80) + 256;
    put32(&mut img, inode + 4, 100);
    put32(&mut img, inode + 28, 0);
    put32(&mut img, inode + 32, 0x10000000);
    put16(&mut img, inode + 128, 32);
    put32(&mut img, inode + 160, 0xea020000);
    img[inode + 164..inode + 168].copy_from_slice(&[4, 7, 52, 0]);
    put32(&mut img, inode + 172, 40);
    img[inode + 180..inode + 184].copy_from_slice(b"data");
    let expected: Vec<u8> = (0..100).collect();
    img[inode + 40..inode + 100].copy_from_slice(&expected[..60]);
    img[inode + 216..inode + 256].copy_from_slice(&expected[60..]);
    fs::write(&path, &img).unwrap();
    assert!(entries(&path).unwrap()[1].recoverable);
    recover(&path, BASE, 18, &out, &Cancel::default()).unwrap();
    assert_eq!(fs::read(&out).unwrap(), expected);
    put32(&mut img, inode + 172, u32::MAX);
    fs::write(&path, &img).unwrap();
    assert!(!entries(&path).unwrap()[1].recoverable);
}

#[test]
fn free_space_uses_absolute_ranges_and_excludes_fixed_metadata() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("disk");
    let mut img = fixture();
    // Even a bitmap advertising a free inode table or backup must not
    // expose those reserved blocks to a free-space carving pass.
    img[block(67)] = 0;
    img[block(3) + 10 / 8] = 1 << ((10 - 1) % 8);
    fs::write(&path, &img).unwrap();
    let mut ranges = Vec::new();
    free_ranges(&path, BASE, &Cancel::default(), |start, len| {
        ranges.push((start, len));
        Ok(())
    })
    .unwrap();
    assert_eq!(
        ranges,
        [
            (block(9) as u64, 1024),
            (block(11) as u64, 54 * 1024),
            (block(71) as u64, 58 * 1024),
        ]
    );
    let cancel = Cancel::default();
    assert!(
        free_ranges(&path, BASE, &cancel, |_, _| {
            cancel.cancel();
            Ok(())
        })
        .is_err()
    );
    assert_eq!(
        free_ranges(&path, BASE, &Cancel::default(), |_, _| {
            Err(io::Error::other("consumer error"))
        })
        .unwrap_err()
        .to_string(),
        "consumer error"
    );
}

#[test]
fn double_and_triple_indirect_pointers_preserve_logical_offsets_and_reject_cycles() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("disk");
    let mut img = fixture();
    let double = 12 + 256;
    let triple = double + 256 * 256;
    put32(&mut img, LIVE + 4, triple * 1024 + 5);
    put32(&mut img, LIVE + 28, 16);
    put32(&mut img, LIVE + 40 + 13 * 4, 17);
    put32(&mut img, LIVE + 40 + 14 * 4, 20);
    img[block(3) + 2] = 0x7f;
    for ptr in [17, 18, 20, 21, 22] {
        put32(&mut img, block(ptr), ptr as u32 + 1);
    }
    fs::write(&path, &img).unwrap();
    let cancel = Cancel::default();
    {
        let snapshot = Snapshot::open(&path).unwrap();
        let v = Volume::open(&snapshot, BASE, &cancel).unwrap();
        let Data::Blocks(runs) = v.map(&v.inode(18).unwrap()).unwrap() else {
            panic!()
        };
        assert_eq!(runs.len(), 3);
        assert_eq!((runs[1].logical, runs[1].physical), (double as u64, 19));
        assert_eq!((runs[2].logical, runs[2].physical), (triple as u64, 23));
    }
    put32(&mut img, block(21), 20);
    fs::write(&path, img).unwrap();
    assert!(!entries(&path).unwrap()[1].recoverable);
}

#[test]
fn display_paths_neutralize_directional_marks_and_root_cannot_be_exported() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("image");
    let out = dir.path().join("out");
    let mut bytes = fixture();
    bytes[block(71) + 32..block(71) + 36].copy_from_slice("\\\u{202e}".as_bytes());
    fs::write(&path, &bytes)?;
    let mut names = vec![];
    filesystem::list(&path, BASE, &Cancel::default(), |f| names.push(f.path))?;
    assert_eq!(names[1], "/nested/��");
    // A corrupted mode field must not turn the reserved root into a regular export.
    put16(&mut bytes, ROOT, 0x81a4);
    fs::write(&path, &bytes)?;
    assert!(filesystem::recover(&path, BASE, 2, &out, &Cancel::default()).is_err());
    assert!(!out.exists());
    Ok(())
}
