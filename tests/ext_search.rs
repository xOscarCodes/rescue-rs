//! Superblock-only fixtures. Group descriptors and file data are intentionally
//! absent, as on images for which normal filesystem traversal is unavailable.
use rescue::{
    Cancel,
    ext::{TargetRange, superblocks, target_ranges},
};
use std::{fs, io};

const BASE: usize = 93;
const OFFSET: u64 = BASE as u64;
const BPG: usize = 64;
const IPG: usize = 16;
const GROUPS: usize = 11;
const LAST: usize = 23;
const UUID: &[u8; 16] = b"0123456789abcdef";

fn put16(b: &mut [u8], i: usize, x: usize) {
    b[i..i + 2].copy_from_slice(&(x as u16).to_le_bytes());
}
fn put32(b: &mut [u8], i: usize, x: usize) {
    b[i..i + 4].copy_from_slice(&(x as u32).to_le_bytes());
}

fn seal(sb: &mut [u8]) {
    // Independent bitwise CRC32C with no final XOR.
    let mut crc = u32::MAX;
    for &b in &sb[..1020] {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 == 0 { 0 } else { 0x82f63b78 };
        }
    }
    put32(sb, 1020, crc as usize);
}

fn at(bs: usize, group: usize) -> usize {
    if group == 0 {
        BASE + 1024
    } else {
        BASE + (usize::from(bs == 1024) + BPG * group) * bs
    }
}

// Deliberately put a copy in every group, including groups that the actual
// sparse layout forbids. Each candidate has the correct group field.
fn fixture(bs: usize, compat: usize, ro: usize) -> Vec<u8> {
    let first = usize::from(bs == 1024);
    let blocks = first + (GROUPS - 1) * BPG + LAST;
    let mut b = vec![0; BASE + blocks * bs];
    for group in 0..GROUPS {
        let p = at(bs, group);
        let sb = &mut b[p..p + 1024];
        put32(sb, 0, GROUPS * IPG);
        put32(sb, 4, blocks);
        put32(sb, 20, first);
        put32(sb, 24, bs.ilog2() as usize - 10);
        put32(sb, 28, bs.ilog2() as usize - 10);
        put32(sb, 32, BPG);
        put32(sb, 36, BPG);
        put32(sb, 40, IPG);
        put16(sb, 56, 0xef53);
        put32(sb, 76, 1);
        put32(sb, 84, 11);
        put16(sb, 88, 128);
        put16(sb, 90, group);
        put32(sb, 92, compat);
        put32(sb, 100, ro);
        sb[104..120].copy_from_slice(UUID);
        sb[120..126].copy_from_slice(b"te/st\n");
        if compat & 0x200 != 0 {
            put32(sb, 588, 2);
            put32(sb, 592, 10);
        }
        if ro & 0x400 != 0 {
            put32(sb, 96, 0xc0);
            put16(sb, 254, 64);
            sb[373] = 1;
            seal(sb);
        }
    }
    b
}

#[test]
fn forced_whole_image_checks_ext_group_three_location_and_checksum() -> io::Result<()> {
    use rescue::disk::{Architecture, inspect_as};
    use std::io::{Seek, SeekFrom, Write};
    let d = tempfile::tempdir()?;
    let path = d.path().join("ext.img");
    for bs in [1024usize, 2048, 4096] {
        let first = usize::from(bs == 1024);
        let bpg = bs * 8;
        let at = (first + 3 * bpg) * bs;
        let blocks = first + 4 * bpg;
        let mut sb = [0; 1024];
        for (offset, value) in [
            (0, 4 * IPG),
            (4, blocks),
            (20, first),
            (24, bs.ilog2() as usize - 10),
            (28, bs.ilog2() as usize - 10),
            (32, bpg),
            (36, bpg),
            (40, IPG),
            (76, 1),
            (96, 0xc0),
            (100, 0x401),
        ] {
            put32(&mut sb, offset, value);
        }
        put16(&mut sb, 56, 0xef53);
        put16(&mut sb, 88, 128);
        put16(&mut sb, 90, 3);
        put16(&mut sb, 254, 64);
        sb[373] = 1;
        sb[120..125].copy_from_slice(b"saved");
        seal(&mut sb);
        for valid in [true, false] {
            if !valid {
                sb[121] ^= 1;
            }
            let mut f = fs::File::create(&path)?;
            f.set_len((blocks * bs) as u64)?;
            f.seek(SeekFrom::Start(at as u64))?;
            f.write_all(&sb)?;
            drop(f);
            let layout = inspect_as(&path, 4096, false, Architecture::None, &Cancel::default())?;
            let p = &layout.partitions[0];
            assert_eq!(p.filesystem.as_deref(), valid.then_some("ext4"));
            if valid {
                assert_eq!(p.name, "saved");
                assert!(p.source.contains("group 3"));
            }
        }
    }
    Ok(())
}

#[test]
fn sparse_dense_and_sparse2_candidates_and_absolute_offsets() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let image = d.path().join("disk");
    for (bs, compat, ro, name, expected) in [
        (1024, 0, 1, "ext2", vec![0, 1, 3, 5, 7, 9]),
        (2048, 4, 0, "ext3", (0..GROUPS as u64).collect()),
        (4096, 0x204, 0x401, "ext4", vec![0, 2, 10]),
    ] {
        let b = fixture(bs, compat, ro);
        fs::write(&image, &b)?;
        let v = superblocks(
            &image,
            OFFSET,
            Some((b.len() - BASE) as u64),
            &Cancel::default(),
        )?;
        assert_eq!(v.iter().map(|s| s.group).collect::<Vec<_>>(), expected);
        for entry in v {
            let p = at(bs, entry.group as usize);
            assert_eq!(entry.offset, p as u64);
            assert_eq!(entry.block, ((p - BASE) / bs) as u64);
            assert_eq!(entry.volume_size, (b.len() - BASE) as u64);
            assert_eq!(entry.block_size, bs as u64);
            assert_eq!(entry.uuid, "30313233-3435-3637-3839-616263646566");
            assert_eq!(entry.label, "te�st�");
            assert_eq!(entry.primary, entry.group == 0);
            assert_eq!(entry.filesystem, name);
            assert_eq!(entry.checksum_verified, ro & 0x400 != 0);
        }
        assert_eq!(fs::read(&image)?, b);
    }
    Ok(())
}

#[test]
fn missing_primary_custom_groups_and_bad_backup_copies() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let image = d.path().join("disk");
    let mut b = fixture(1024, 4, 0x401);
    // Corrupt the primary checksum, one backup checksum and a group number.
    b[at(1024, 0) + 120] ^= 1;
    b[at(1024, 3) + 1020] ^= 1;
    let wrong = at(1024, 5);
    put16(&mut b, wrong + 90, 3);
    seal(&mut b[wrong..wrong + 1024]);
    // A correct checksum alone cannot associate the wrong UUID with this set.
    let foreign = at(1024, 7);
    b[foreign + 104] ^= 1;
    seal(&mut b[foreign..foreign + 1024]);
    fs::write(&image, &b)?;
    let c = Cancel::default();
    let items = superblocks(&image, OFFSET, None, &c)?;
    assert_eq!(items.iter().map(|s| s.group).collect::<Vec<_>>(), [1, 9]);
    assert!(target_ranges(&image, OFFSET, &[0], &[], &c).is_err());
    assert!(superblocks(&image, OFFSET, Some((b.len() - BASE - 1) as u64), &c)?.is_empty());
    assert!(superblocks(&image, OFFSET + 1, None, &c)?.is_empty());
    c.cancel();
    assert!(superblocks(&image, OFFSET, None, &c).is_err());
    assert_eq!(fs::read(&image)?, b);
    Ok(())
}

#[test]
fn inode_boundary_one_based_coalescing_order_and_clipped_final_group() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let image = d.path().join("disk");
    for bs in [1024, 4096] {
        let b = fixture(bs, 0, 1);
        fs::write(&image, &b)?;
        let c = Cancel::default();
        let span = (bs * BPG) as u64;
        let start = OFFSET + if bs == 1024 { 1024 } else { 0 };
        let ranges = target_ranges(
            &image,
            OFFSET,
            &[10, 1, 4, 4],
            &[1, 16, 17, 32, 81, 176],
            &c,
        )?;
        assert_eq!(
            ranges,
            [
                TargetRange {
                    offset: start,
                    length: 2 * span,
                    first_group: 0,
                    last_group: 1,
                    block_size: bs as u64
                },
                TargetRange {
                    offset: start + 4 * span,
                    length: 2 * span,
                    first_group: 4,
                    last_group: 5,
                    block_size: bs as u64
                },
                TargetRange {
                    offset: start + 10 * span,
                    length: (bs * LAST) as u64,
                    first_group: 10,
                    last_group: 10,
                    block_size: bs as u64
                },
            ]
        );
        assert_eq!(ranges[2].offset + ranges[2].length, b.len() as u64);
        assert_eq!(
            target_ranges(&image, OFFSET, &[], &[IPG as u64], &c)?[0].first_group,
            0
        );
        assert_eq!(
            target_ranges(&image, OFFSET, &[], &[IPG as u64 + 1], &c)?[0].first_group,
            1
        );
        assert!(target_ranges(&image, OFFSET, &[], &[], &c).is_err());
        assert!(target_ranges(&image, OFFSET, &[11], &[], &c).is_err());
        for bad in [0, 177, u64::MAX] {
            assert!(target_ranges(&image, OFFSET, &[0], &[bad], &c).is_err());
        }
        c.cancel();
        assert!(target_ranges(&image, OFFSET, &[0], &[], &c).is_err());
    }
    Ok(())
}

#[test]
fn impossible_layouts_never_produce_ranges() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let image = d.path().join("disk");
    let c = Cancel::default();
    for (field, value) in [
        (4, 0),
        (12, 65535),
        (16, 177),
        (20, 1),
        (24, 100),
        (32, 0),
        (40, 0),
        (336, u32::MAX as usize),
    ] {
        let mut b = fixture(4096, 4, 0x401);
        let primary = &mut b[BASE + 1024..BASE + 2048];
        put32(primary, field, value);
        seal(primary);
        fs::write(&image, b)?;
        assert!(
            target_ranges(&image, OFFSET, &[0], &[], &c).is_err(),
            "field {field}"
        );
    }
    assert!(superblocks(&image, u64::MAX, None, &c).is_err());
    assert!(superblocks(&image, OFFSET, Some(u64::MAX), &c).is_err());
    assert!(superblocks(&image, OFFSET, Some(2047), &c).is_err());
    Ok(())
}

#[test]
fn bigalloc_group_zero_and_shifted_backup_addresses() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let image = d.path().join("disk");
    let src = fixture(1024, 4, 0x601);
    let mut b = vec![0; src.len() - 1024];
    let blocks = (b.len() - BASE) / 1024;
    for group in [0, 1, 3, 5, 7, 9] {
        let at = at(1024, group);
        let pos = if group == 0 { at } else { at - 1024 };
        let sb = &mut b[pos..pos + 1024];
        sb.copy_from_slice(&src[at..at + 1024]);
        put32(sb, 4, blocks);
        put32(sb, 20, 0);
        put32(sb, 28, 2);
        put32(sb, 36, BPG / 4);
        seal(sb);
    }
    fs::write(&image, &b)?;
    let c = Cancel::default();
    let copies = superblocks(&image, OFFSET, None, &c)?;
    assert_eq!(copies.len(), 6);
    assert_eq!(copies[0].block, 1);
    assert_eq!(copies[1].block, BPG as u64);
    assert_eq!(
        target_ranges(&image, OFFSET, &[0], &[], &c)?[0].offset,
        OFFSET
    );
    b[BASE + 1024..BASE + 2048].fill(0);
    fs::write(&image, b)?;
    assert_eq!(superblocks(&image, OFFSET, None, &c)?, copies[1..]);
    Ok(())
}

#[test]
fn carve_group_union_stops_at_each_boundary_and_respects_the_window() -> io::Result<()> {
    use rescue::{Event, Options, run_targeted};
    let d = tempfile::tempdir()?;
    let image = d.path().join("image");
    let sig = d.path().join("extra.sig");
    fs::write(&sig, "target 0 \"UniqueMarker42\"\n")?;
    let mut bytes = fixture(1024, 0, 1);
    for g in 1..=5 {
        let pos = at(1024, g) + 4096;
        bytes[pos..pos + 14].copy_from_slice(b"UniqueMarker42");
    }
    fs::write(&image, bytes)?;
    let opts = Options {
        offset: OFFSET,
        length: Some((at(1024, 4) + 8192 - BASE) as u64),
        formats: vec!["target".into()],
        signature_file: Some(sig),
        ..Options::default()
    };
    let out = d.path().join("out");
    let mut hits = vec![];
    let stats = run_targeted(
        &image,
        Some(&out),
        &opts,
        &[2, 4, 4],
        &[33],
        &Cancel::default(),
        |ev| {
            if let Event::Found(f) = ev {
                hits.push((f.offset, f.size))
            }
        },
    )?;
    assert_eq!(
        hits,
        vec![
            ((at(1024, 2) + 4096) as u64, 61440),
            ((at(1024, 4) + 4096) as u64, 4096)
        ]
    );
    assert_eq!(stats.scanned, stats.total);
    assert_eq!(stats.skipped_allocated, 0);
    assert_eq!(stats.skipped_unselected, stats.total - 65536 - 8192);
    assert!(rescue::verify(&out)?.ok());
    let other = d.path().join("other");
    assert!(
        run_targeted(
            &image,
            Some(&other),
            &opts,
            &[999],
            &[],
            &Cancel::default(),
            |_| {}
        )
        .is_err()
    );
    assert!(!other.exists());
    Ok(())
}

#[test]
fn resumed_group_and_inode_selection_preserves_exclusions() -> io::Result<()> {
    use rescue::{Event, Options, resume_targeted, run_targeted};
    let d = tempfile::tempdir()?;
    let image = d.path().join("image");
    let sig = d.path().join("extra.sig");
    let old = d.path().join("old");
    let out = d.path().join("out");
    fs::write(&sig, "target 0 \"UniqueMarker42\"\n")?;
    let mut bytes = fixture(1024, 0, 1);
    for g in 1..=5 {
        let pos = at(1024, g) + 4096;
        bytes[pos..pos + 14].copy_from_slice(b"UniqueMarker42");
    }
    fs::write(&image, bytes)?;
    let opts = Options {
        offset: OFFSET,
        formats: vec!["target".into()],
        signature_file: Some(sig),
        ..Options::default()
    };
    let cancel = Cancel::default();
    let stats = run_targeted(&image, Some(&old), &opts, &[2], &[65], &cancel, |ev| {
        if matches!(ev, Event::Found(_)) {
            cancel.cancel();
        }
    })?;
    assert!(stats.cancelled && stats.files == 1);
    let resume = |inode| {
        resume_targeted(
            &image,
            &old,
            &out,
            &opts,
            &[2],
            &[inode],
            &Cancel::default(),
            |_| {},
        )
    };
    assert!(resume(49).is_err());
    assert!(!out.exists());
    let complete = resume(65)?;
    assert_eq!(complete.files, 2);
    assert_eq!(complete.skipped_unselected, complete.total - 2 * 65536);
    assert!(rescue::verify(&out)?.ok());
    Ok(())
}

#[test]
fn deep_recovers_ext_starts_from_eligible_groups_only() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let image = dir.path().join("disk");
    for (bs, compat, ro, name, first) in [
        (1024, 0, 1, "ext2", 1),
        (2048, 4, 0, "ext3", 1),
        (4096, 0x204, 0x401, "ext4", 2),
    ] {
        let mut b = fixture(bs, compat, ro);
        if name == "ext4" {
            b[at(bs, 0) + 120] ^= 1; // keep the magic but break the checksum
        } else {
            b[at(bs, 0)..at(bs, 0) + 1024].fill(0);
        }
        let base = 4096;
        let mut disk = [vec![0; base], b[BASE..].to_vec()].concat();
        let pos = base + at(bs, first) - BASE;
        fs::write(&image, &disk)?;
        let scan = || rescue::disk::inspect(&image, 4096, true, &Cancel::default());
        let layout = scan()?;
        assert_eq!(layout.partitions.len(), 1, "{layout:?}");
        let p = &layout.partitions[0];
        assert_eq!(p.offset, base as u64);
        assert_eq!(p.size, (b.len() - BASE) as u64);
        assert_eq!(p.name, "te�st�");
        assert_eq!(p.filesystem.as_deref(), Some(name));
        assert_eq!(
            p.source,
            format!("{name} backup superblock at byte {pos} (group {first})")
        );
        fs::write(&image, &disk[..disk.len() - 1])?;
        assert!(scan()?.partitions.is_empty());
        if name == "ext4" {
            // sparse_super2 only permits groups 2 and 10.
            for group in [2, 10] {
                disk[base + at(bs, group) - BASE + 1020] ^= 1;
            }
            fs::write(&image, &disk)?;
            assert!(scan()?.partitions.is_empty());
        }
    }
    Ok(())
}

#[test]
fn rebuild_from_alternate_superblock_rechecks_group_and_checksum() -> io::Result<()> {
    use rescue::disk::{MbrPartition, Table, inspect, rebuild_with_backups};
    let dir = tempfile::tempdir()?;
    let image = dir.path().join("input");
    let start = 64 * 4096;
    let at = |group| (start + at(1024, group) - BASE) as u64;
    let src = fixture(1024, 0, 0x401);
    let mut disk = vec![0; start + src.len() - BASE + 64 * 4096];
    disk[start + 2048..start + src.len() - BASE].copy_from_slice(&src[BASE + 2048..]);
    fs::write(&image, &disk)?;
    let cancel = Cancel::default();
    let part = MbrPartition {
        offset: start as u64,
        ..Default::default()
    };
    let rebuild = |dst: &str, records: &[u64]| {
        let dst = dir.path().join(dst);
        let result =
            rebuild_with_backups(&image, &dst, 4096, Table::Gpt, &[part], records, &cancel);
        if result.is_err() {
            assert!(!dst.exists());
        }
        result.map(|()| dst)
    };
    assert!(rebuild("sparse", &[at(2)]).is_err());
    let dst = rebuild("valid", &[at(1)])?;
    let layout = inspect(&dst, 4096, true, &cancel)?;
    let p = &layout.partitions[0];
    assert_eq!((p.offset, p.size), (part.offset, (src.len() - BASE) as u64));
    assert_eq!(p.filesystem.as_deref(), Some("ext4"));
    assert_eq!(fs::read(&image)?, disk);
    for position in [512, 4096] {
        let mut conflict = disk.clone();
        conflict[start + position..start + position + 8].copy_from_slice(b"EFI PART");
        fs::write(&image, conflict)?;
        assert!(rebuild("nested-gpt", &[at(1)]).is_err());
    }
    let mut conflict = disk.clone();
    conflict[start + 1024..start + 2048].copy_from_slice(&src[BASE + 1024..BASE + 2048]);
    conflict[start + 1128] ^= 1;
    fs::write(&image, conflict)?;
    assert!(rebuild("conflicting_uuid", &[at(1)]).is_err());
    disk[at(1) as usize + 119] ^= 1;
    fs::write(&image, disk)?;
    assert!(rebuild("corrupt", &[at(1)]).is_err());
    Ok(())
}
