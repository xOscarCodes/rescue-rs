//! Expert initialization is intentionally independent of automatic repairs.
use rescue::{Cancel, boot::init_fat_root, fatvol};
use std::{fs, io};

fn put16(b: &mut [u8], at: usize, n: usize) {
    b[at..at + 2].copy_from_slice(&(n as u16).to_le_bytes());
}

fn get16(b: &[u8], at: usize) -> usize {
    u16::from_le_bytes(b[at..at + 2].try_into().unwrap()) as usize
}

fn link(table: &mut [u8], bits: usize, n: usize, value: usize) {
    let at = n * bits / 8;
    if bits == 12 {
        let shift = (n % 2) * 4;
        let word = (get16(table, at) & !(0xfff << shift)) | ((value & 0xfff) << shift);
        put16(table, at, word);
    } else {
        put16(table, at, value);
    }
}

// Two orphan chains, one fragmented. A bad cluster remains unavailable.
fn fixture(bits: usize, ss: usize) -> (Vec<u8>, usize, usize) {
    let count = if bits == 12 { 900 } else { 4400 };
    let table = ((count + 2) * bits).div_ceil(ss * 8);
    let root = (2 + 2 * table) * ss;
    let heap = root + 3 * ss;
    let mut d = vec![0; heap + count * ss];
    d[..11].copy_from_slice(b"\xeb\x3c\x90TESTFAT ");
    put16(&mut d, 11, ss);
    d[13] = 1;
    put16(&mut d, 14, 2);
    d[16] = 2;
    put16(&mut d, 17, 3 * ss / 32);
    let total = d.len() / ss;
    put16(&mut d, 19, total);
    d[21] = 0xf8;
    put16(&mut d, 22, table);
    d[510..512].copy_from_slice(&[0x55, 0xaa]);
    for at in [2 * ss, (2 + table) * ss] {
        for (n, value) in [
            (0, 0xfff8),
            (1, 0xffff),
            (2, 9),
            (9, 3),
            (3, 0xffff),
            (5, 0xffff),
            (6, 0xfff7),
        ] {
            link(&mut d[at..], bits, n, value);
        }
    }
    d[root..root + ss].fill(0xff);
    d[root + 2 * ss..heap].fill(0xaa);
    d[heap..heap + ss].fill(0x4d);
    (d, root, heap)
}

fn refuse(d: &[u8]) -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("disk");
    let dst = tmp.path().join("new");
    fs::write(&src, d)?;
    let result = init_fat_root(&src, &dst, 0, d.len() as u64, 512, &Cancel::default());
    assert!(result.is_err(), "{result:?}");
    assert!(fs::read(&src)? == d);
    assert_eq!(fs::read_dir(tmp.path())?.count(), 1);
    Ok(())
}

#[test]
fn clears_only_the_fixed_root_and_keeps_the_chains() -> io::Result<()> {
    let cancel = Cancel::default();
    for (bits, ss) in [(12, 512), (12, 4096), (16, 512), (16, 1024)] {
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("disk");
        let dst = tmp.path().join("new");
        let (volume, root, heap) = fixture(bits, ss);
        let base = 2 * ss;
        let mut disk = vec![0x11; base];
        disk.extend_from_slice(&volume);
        disk.extend_from_slice(&[0xab; 37]);
        fs::write(&src, &disk)?;
        let result = init_fat_root(
            &src,
            &dst,
            base as u64,
            volume.len() as u64,
            ss as u32,
            &cancel,
        )?;
        assert!(result.contains(&format!(
            "FAT{bits} root at bytes {}..{}",
            base + root,
            base + heap
        )));
        assert!(result.contains("2 orphan chains across 4 allocated clusters"));
        assert!(fs::read(&src)? == disk);
        disk[base + root..base + heap].fill(0);
        assert!(fs::read(&dst)? == disk);
        fatvol::list(&dst, base as u64, &cancel, |e| {
            panic!("unexpected entry {e:?}")
        })?;
    }
    Ok(())
}

#[test]
fn refuses_surviving_records_even_after_a_terminator() -> io::Result<()> {
    let (mut d, root, heap) = fixture(12, 512);
    for attr in [0x08, 0x0f, 0x10, 0x20] {
        for first in [b'A', 0xe5] {
            let mut copy = d.clone();
            let entry = &mut copy[heap - 32..heap];
            entry.fill(0);
            entry[..11].copy_from_slice(b"ARCHIVE TXT");
            entry[0] = first;
            entry[11] = attr;
            refuse(&copy)?;
        }
    }
    for fill in [0xe5, 0x20, 0] {
        d[root..heap].fill(fill);
        refuse(&d)?;
    }
    d[root..heap].fill(0xff);
    d[heap - 1] = 0xab;
    refuse(&d)
}

#[test]
fn rejects_crosslinks_free_or_bad_terminals_out_of_range_and_cycles() -> io::Result<()> {
    let (d, _, _) = fixture(12, 512);
    for (n, link_to) in [
        (5, 3),
        (9, 7),
        (9, 6),
        (9, 902),
        (3, 2),
        (5, 5),
        (0, 0),
        (1, 0),
    ] {
        let mut copy = d.clone();
        for at in [2 * 512, (2 + get16(&d, 22)) * 512] {
            link(&mut copy[at..], 12, n, link_to);
        }
        refuse(&copy)?;
    }
    let mut damaged = d;
    damaged[2 * 512 + 77] ^= 1;
    refuse(&damaged)
}

#[test]
fn rejects_wrong_geometry_conflicts_cancellation_and_collisions() -> io::Result<()> {
    let (mut d, _, _) = fixture(12, 512);
    for (at, b) in [(13, 3), (16, 1), (17, 0), (510, 0), (21, 0xf0)] {
        let mut copy = d.clone();
        copy[at] = b;
        refuse(&copy)?;
    }
    d[512..520].copy_from_slice(b"EFI PART");
    refuse(&d)?;
    d[512..520].fill(0);
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("disk");
    let dst = tmp.path().join("new");
    let cancel = Cancel::default();
    let len = d.len() as u64;
    let mut embedded = vec![0; 512];
    embedded.extend_from_slice(&d);
    embedded[512 + 28] = 2;
    fs::write(&src, &embedded)?;
    assert!(init_fat_root(&src, &dst, 512, len, 512, &cancel).is_err());
    fs::write(&src, &d)?;
    for (base, length, ss) in [
        (0, len, 0),
        (0, len, 4096),
        (1, len - 1, 512),
        (0, len - 512, 512),
        (u64::MAX - 511, len, 512),
    ] {
        assert!(init_fat_root(&src, &dst, base, length, ss, &cancel).is_err());
    }
    assert!(init_fat_root(&src, &src, 0, len, 512, &cancel).is_err());
    fs::write(&dst, b"existing")?;
    assert_eq!(
        init_fat_root(&src, &dst, 0, len, 512, &cancel)
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(&dst)?, b"existing");
    cancel.cancel();
    assert!(init_fat_root(&src, &tmp.path().join("aborted"), 0, len, 512, &cancel).is_err());
    assert_eq!(fs::read_dir(tmp.path())?.count(), 2);
    assert!(fs::read(src)? == d);
    Ok(())
}

#[test]
#[ignore = "requires mkfs.fat and fsck.fat"]
fn native_fixed_root() -> io::Result<()> {
    use std::{
        io::{Read, Seek, SeekFrom, Write},
        process::Command,
    };
    for (bits, length) in [(12, 1440 << 10), (16, 32 << 20), (32, 64 << 20)] {
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("volume");
        let dst = tmp.path().join("repaired");
        fs::File::create_new(&src)?.set_len(length)?;
        let format = Command::new("mkfs.fat")
            .args(["-F", &bits.to_string()])
            .arg(&src)
            .output()?;
        assert!(format.status.success(), "{format:?}");
        let cancel = Cancel::default();
        assert!(init_fat_root(&src, &dst, 0, length, 512, &cancel).is_err());
        if bits == 32 {
            continue;
        }
        let mut image = fs::OpenOptions::new().read(true).write(true).open(&src)?;
        let mut boot = [0; 512];
        image.read_exact(&mut boot)?;
        let root = (get16(&boot, 14) + 2 * get16(&boot, 22)) * 512;
        let size = get16(&boot, 17) * 32;
        image.seek(SeekFrom::Start(root as u64))?;
        image.write_all(&vec![0xff; size])?;
        drop(image);
        let report = init_fat_root(&src, &dst, 0, length, 512, &cancel)?;
        eprintln!("{report}");
        let check = Command::new("fsck.fat").arg("-n").arg(&dst).output()?;
        assert!(check.status.success(), "{check:?}");
    }
    Ok(())
}

#[test]
fn refuses_clustered_roots_and_conflicting_partition_entries() -> io::Result<()> {
    let (d, _, _) = fixture(12, 512);
    let mut mbr = d.clone();
    mbr[446 + 4] = 6;
    mbr[446 + 8] = 1;
    mbr[446 + 12] = 32;
    refuse(&mbr)?;

    // A small explicitly formatted FAT32 volume with a cluster-backed root
    // and no backup cannot be treated as a zero-length fixed root.
    let mut fat32 = d;
    fat32[13] = 4;
    put16(&mut fat32, 17, 0);
    put16(&mut fat32, 22, 0);
    put16(&mut fat32, 36, 3);
    put16(&mut fat32, 44, 2);
    put16(&mut fat32, 48, 0xffff);
    for start in [2 * 512, 5 * 512] {
        fat32[start..start + 3 * 512].fill(0);
        fat32[start..start + 12].copy_from_slice(&[
            0xf8, 0xff, 0xff, 0x0f, 0xff, 0xff, 0xff, 0x0f, 0xff, 0xff, 0xff, 0x0f,
        ]);
    }
    refuse(&fat32)
}
