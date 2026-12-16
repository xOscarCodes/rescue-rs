//! Synthetic images exercise the public entry point. No mount, raw device,
//! host filesystem utilities, or external image files are required.
use rescue::{
    Cancel,
    disk::{Architecture, Layout, inspect, inspect_as},
};
use sha2::{Digest, Sha256};
use std::{fs, io};

fn put(b: &mut [u8], at: usize, data: &[u8]) {
    b[at..at + data.len()].copy_from_slice(data);
}
fn le16(b: &mut [u8], at: usize, x: u16) {
    put(b, at, &x.to_le_bytes());
}
fn le32(b: &mut [u8], at: usize, x: u32) {
    put(b, at, &x.to_le_bytes());
}
fn le64(b: &mut [u8], at: usize, x: u64) {
    put(b, at, &x.to_le_bytes());
}
fn be16(b: &mut [u8], at: usize, x: u16) {
    put(b, at, &x.to_be_bytes());
}
fn be32(b: &mut [u8], at: usize, x: u32) {
    put(b, at, &x.to_be_bytes());
}

fn checksum(b: &mut [u8], at: usize) {
    le16(b, at, 0);
    let word = b
        .as_chunks::<2>()
        .0
        .iter()
        .fold(0, |x, w| x ^ u16::from_le_bytes(*w));
    le16(b, at, word);
}

fn read(b: &[u8], ss: u32, deep: bool) -> io::Result<Layout> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("disk.img");
    fs::write(&path, b)?;
    let result = inspect(&path, ss, deep, &Cancel::default());
    assert_eq!(fs::read(&path)?, b);
    result
}

// A mixed image can have a valid DOS entry as well as a second label.
// Explicit selection must still run that label's own checks.
fn check_mixed(b: &[u8], ss: u32, arch: Architecture, expected: &Layout) -> io::Result<()> {
    let mut mixed = b.to_vec();
    mbr(&mut mixed, 0x83, 1, 2);
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("mixed.img");
    fs::write(&path, &mixed)?;
    let cancel = Cancel::default();
    assert_eq!(inspect(&path, ss, false, &cancel)?.scheme, "MBR");
    let selected = inspect_as(&path, ss, false, arch, &cancel)?;
    assert_eq!(selected.scheme, expected.scheme);
    assert_eq!(selected.partitions, expected.partitions);
    assert_eq!(fs::read(path)?, mixed);
    Ok(())
}

fn mbr(b: &mut [u8], kind: u8, start: u32, len: u32) {
    b[450] = kind;
    le32(b, 454, start);
    le32(b, 458, len);
    put(b, 510, b"\x55\xaa");
}

fn apple_entry(b: &mut [u8], name: &[u8], kind: &[u8], start: u32, n: u32) {
    put(b, 0, b"PM");
    be32(b, 4, 2);
    be32(b, 8, start);
    be32(b, 12, n);
    put(b, 16, name);
    put(b, 48, kind);
    be32(b, 84, n);
}

fn hfs_plus(b: &mut [u8], hx: bool) {
    put(b, 1024, if hx { b"HX\0\x05" } else { b"H+\0\x04" });
    be32(b, 1064, 4096);
    be32(b, 1068, 4);
    be32(b, 1072, 2);
}

#[test]
fn apple_physical_blocks_map_fallback_and_invalid_entries() -> io::Result<()> {
    for unit in [512, 2048, 4096] {
        let mut b = vec![0; 64 * unit];
        put(&mut b, 0, b"ER");
        be16(&mut b, 2, unit as u16);
        be32(&mut b, 4, 64);
        apple_entry(&mut b[unit..], b"Apple", b"Apple_partition_map", 1, 7);
        apple_entry(&mut b[2 * unit..], b"Test\nName", b"Apple_HFS", 8, 32);
        hfs_plus(&mut b[8 * unit..], false);
        let l = read(&b, 512, true)?;
        assert_eq!(l.scheme, "APM");
        check_mixed(&b, 512, Architecture::Apm, &l)?;
        assert!(l.warnings.is_empty());
        assert_eq!(l.partitions.len(), 2);
        let p = &l.partitions[1];
        assert_eq!(p.name, "TestName");
        assert_eq!(p.kind, "Apple_HFS");
        assert_eq!(p.offset, 8 * unit as u64);
        assert_eq!(p.size, 32 * unit as u64);
        assert_eq!(p.filesystem.as_deref(), Some("HFS+"));
        if unit == 512 {
            let mut no_dd = b.clone();
            no_dd[..512].fill(0);
            let l = read(&no_dd, 512, false)?;
            assert_eq!(l.scheme, "APM");
            assert!(l.warnings.iter().any(|s| s.contains("descriptor")));
            mbr(&mut no_dd, 0xaf, 8, 32);
            assert_eq!(read(&no_dd, 512, false)?.scheme, "MBR");
        }
        for (pos, bad) in [
            (unit + 4, u32::MAX),
            (2 * unit + 4, 3),
            (2 * unit + 8, 6),
            (2 * unit + 12, 60),
            (2 * unit + 84, u32::MAX),
        ] {
            let mut malformed = b.clone();
            be32(&mut malformed, pos, bad);
            assert_eq!(read(&malformed, 512, false)?.scheme, "unknown");
        }
    }
    Ok(())
}

#[test]
fn sun_labels_require_checksums_and_sane_geometry() -> io::Result<()> {
    let mut b = vec![0; 128 * 512];
    be16(&mut b, 436, 2);
    be16(&mut b, 438, 4);
    b[143] = 0x83;
    be32(&mut b, 444, 3);
    be32(&mut b, 448, 32);
    b[151] = 5; // whole disk
    be32(&mut b, 464, 128);
    be16(&mut b, 508, 0xdabe);
    checksum(&mut b[..512], 510);
    let l = read(&b, 512, false)?;
    assert_eq!(l.scheme, "Sun");
    assert_eq!(l.partitions.len(), 1);
    assert_eq!(l.partitions[0].offset, 24 * 512);
    b[1] ^= 1;
    assert_eq!(read(&b, 512, false)?.scheme, "unknown");
    be32(&mut b, 436, u32::MAX);
    be32(&mut b, 444, u32::MAX);
    checksum(&mut b[..512], 510);
    assert_eq!(read(&b, 4096, false)?.scheme, "unknown");

    b[..512].fill(0);
    let s = &mut b[512..1024];
    le32(s, 12, 0x600ddeee);
    le16(s, 28, 1024);
    le16(s, 30, 16);
    le16(s, 72, 2);
    le32(s, 76, 2);
    le32(s, 80, 40);
    le16(s, 508, 0xdabe);
    checksum(s, 510);
    let l = read(&b, 512, false)?;
    assert_eq!(l.scheme, "Solaris VTOC");
    check_mixed(&b, 512, Architecture::Solaris, &l)?;
    assert_eq!(l.partitions[0].offset, 2048);
    assert_eq!(l.partitions[0].size, 40960);
    b[1023] ^= 1;
    assert_eq!(read(&b, 512, false)?.scheme, "unknown");
    Ok(())
}

fn bsd(b: &mut [u8], big: bool) {
    let write16 = if big { be16 } else { le16 };
    let write32 = if big { be32 } else { le32 };
    write32(b, 0, 0x82564557);
    write32(b, 40, 512);
    write32(b, 132, 0x82564557);
    write16(b, 138, 3);
    write32(b, 148, 16);
    write32(b, 152, 8);
    b[160] = 7;
    write32(b, 164, 8);
    write32(b, 168, 24);
    b[176] = 1;
    write32(b, 180, 32); // raw, FS_UNUSED
    checksum(&mut b[..148 + 3 * 16], 136);
}

#[test]
fn bsd_label_endianness_nested_slices_and_checksums() -> io::Result<()> {
    for (pos, big) in [(512, false), (64, true), (4096, false)] {
        let mut b = vec![0; 32 * 512];
        bsd(&mut b[pos..], big);
        let ss = if pos == 4096 { 4096 } else { 512 };
        let l = read(&b, ss, false)?;
        assert_eq!(l.scheme, "BSD");
        check_mixed(&b, ss, Architecture::Bsd, &l)?;
        assert_eq!(l.partitions.len(), 2);
        assert_eq!(l.partitions[0].name, "a");
        assert_eq!(l.partitions[0].offset, 4096);
        assert_eq!(l.partitions[1].kind, "0x01");
        b[pos + 136] ^= 1;
        assert_eq!(read(&b, ss, false)?.scheme, "unknown");
    }
    let mut b = vec![0; 64 * 512];
    bsd(&mut b[64..], false);
    b[200] ^= 1;
    let sum = b[..504]
        .as_chunks::<8>()
        .0
        .iter()
        .fold(0u64, |sum, x| sum.wrapping_add(u64::from_le_bytes(*x)));
    le64(&mut b, 504, sum);
    let l = read(&b, 512, false)?;
    assert_eq!(l.scheme, "BSD");
    assert!(l.warnings.iter().any(|w| w.contains("Alpha")));
    b[504] ^= 1;
    assert_eq!(read(&b, 512, false)?.scheme, "unknown");
    b.fill(0);
    mbr(&mut b, 0xa5, 16, 32);
    bsd(&mut b[17 * 512..], false);
    let l = read(&b, 512, false)?;
    assert_eq!(l.scheme, "MBR");
    assert_eq!(l.partitions[0].filesystem.as_deref(), Some("BSD disklabel"));
    Ok(())
}

#[test]
fn xbox_requires_fatx_at_fixed_boundary_and_humax_reverses_words() -> io::Result<()> {
    let mut b = vec![0; 1 << 20];
    put(&mut b, 0x600, b"BRFR");
    assert_eq!(read(&b, 512, false)?.scheme, "unknown");
    put(&mut b, 0x80000, b"FATX");
    le32(&mut b, 0x80008, 32);
    le32(&mut b, 0x8000c, 1);
    let l = read(&b, 512, true)?;
    assert_eq!(l.scheme, "Xbox");
    assert_eq!(l.partitions.len(), 1);
    assert_eq!(l.partitions[0].filesystem.as_deref(), Some("FATX"));
    assert_eq!(l.partitions[0].size, 0x80000);
    b[..0x80000].fill(0);
    let l = read(&b, 512, true)?;
    assert_eq!(l.partitions[0].kind, "header");
    assert_eq!(l.partitions[0].size, 4096);
    b.fill(0);
    be32(&mut b, 450, 12);
    be32(&mut b, 458, 6);
    put(&mut b, 510, b"\x55\xaa");
    for w in b[..512].as_chunks_mut::<4>().0 {
        w.reverse();
    }
    let l = read(&b, 512, false)?;
    assert_eq!(l.scheme, "Humax");
    assert_eq!(l.partitions[0].size, 12 * 512);
    assert_eq!(l.partitions[0].offset, 6 * 512);
    Ok(())
}

#[test]
fn hfs_families_avoid_alternate_headers_and_reject_inconsistent_free_counts() -> io::Result<()> {
    let mut b = vec![0; 128 * 1024];
    put(&mut b, 1024, b"BD");
    be16(&mut b, 1042, 26);
    be32(&mut b, 1044, 512);
    be16(&mut b, 1052, 4);
    put(&mut b, 1060, b"\x03Mac");
    hfs_plus(&mut b[16384..], false);
    hfs_plus(&mut b[32768..], true);
    for start in [0, 16384, 32768] {
        b.copy_within(start + 1024..start + 1536, start + 16384 - 1024);
    }
    let l = read(&b, 512, true)?;
    assert_eq!(l.partitions.len(), 3);
    assert_eq!(l.partitions[0].name, "Mac");
    for (i, fs) in ["HFS", "HFS+", "HFSX"].iter().enumerate() {
        assert_eq!(l.partitions[i].filesystem.as_deref(), Some(*fs));
        assert_eq!(l.partitions[i].offset, 16384 * i as u64);
        assert_eq!(l.partitions[i].size, 16384);
    }
    b.fill(0);
    hfs_plus(&mut b, false);
    be32(&mut b, 1072, 5);
    assert!(read(&b, 512, true)?.partitions.is_empty());
    Ok(())
}

fn apfs(b: &mut [u8], size: u32, blocks: u64) {
    le64(b, 8, 1);
    le32(b, 24, 0x80000001);
    put(b, 32, b"NXSB");
    le32(b, 36, size);
    le64(b, 40, blocks);
    b[72..88].fill(0x1a);
    le32(b, 104, 2);
    le32(b, 108, 2);
    // Encode the two check words separately from the verification routine.
    let modulus = u32::MAX as u64;
    let (mut sum, mut acc) = (0, 0);
    for w in b[8..size as usize].as_chunks::<4>().0 {
        sum = (sum + u32::from_le_bytes(*w) as u64) % modulus;
        acc = (acc + sum) % modulus;
    }
    let a = modulus - (sum + acc) % modulus;
    let c = modulus - (sum + a) % modulus;
    le32(b, 0, a as u32);
    le32(b, 4, c as u32);
}

#[test]
fn apfs_fletcher_check_over_entire_block_and_checkpoint_suppression() -> io::Result<()> {
    let mut b = vec![0; 256 * 1024];
    apfs(&mut b, 8192, 16);
    b.copy_within(..8192, 8192);
    let l = read(&b, 4096, true)?;
    assert_eq!(l.partitions.len(), 1);
    assert_eq!(l.partitions[0].size, 128 * 1024);
    assert_eq!(l.partitions[0].filesystem.as_deref(), Some("APFS"));
    b[8192..].fill(0);
    b[8191] ^= 1;
    assert!(read(&b, 4096, true)?.partitions.is_empty());
    apfs(&mut b, 8192, u64::MAX);
    assert!(read(&b, 4096, true)?.partitions.is_empty());
    Ok(())
}

#[test]
fn btrfs_superblock_across_scan_window_uses_device_length_and_checksum() -> io::Result<()> {
    let start = (4 << 20) - 512;
    let mut b = vec![0; start + 131072];
    let s = &mut b[start + 65536..][..4096];
    le64(s, 48, 65536);
    put(s, 64, b"_BHRfS_M");
    le64(s, 112, 262144);
    le64(s, 136, 2);
    le32(s, 144, 4096);
    le32(s, 148, 16384);
    le64(s, 209, 131072);
    le32(s, 233, 4096);
    put(s, 299, b"Secure");
    le32(s, 0, 0xe1ab5116); // CRC32C over bytes 32..4096
    let l = read(&b, 512, true)?;
    assert_eq!(l.partitions.len(), 1);
    let p = &l.partitions[0];
    assert_eq!(p.offset, start as u64);
    assert_eq!(p.size, 131072);
    assert_eq!(p.filesystem.as_deref(), Some("Btrfs"));
    assert_eq!(p.name, "Secure");
    b[start + 65536 + 4095] ^= 1;
    assert!(read(&b, 512, true)?.partitions.is_empty());
    let s = &mut b[start + 65536..][..4096];
    s[..32].fill(0);
    le16(s, 196, 2);
    let checksum = Sha256::digest(&s[32..]);
    put(s, 0, &checksum);
    mbr(&mut b, 0x83, (start / 512) as u32, 256);
    let l = read(&b, 512, false)?;
    assert_eq!(l.partitions[0].filesystem.as_deref(), Some("Btrfs"));
    // A probe must never borrow a superblock from the next partition.
    mbr(&mut b, 0x83, (start / 512) as u32, 128);
    assert!(read(&b, 512, false)?.partitions[0].filesystem.is_none());
    Ok(())
}

#[test]
fn luks_header_extents_never_imply_an_encrypted_payload_size() -> io::Result<()> {
    let mut b = vec![0; 128 * 1024];
    for pos in [4096, 65536] {
        put(&mut b, pos, b"LUKS\xba\xbe");
        put(&mut b, pos + 168, b"819f90c3-fdcb-4fe7-98c8-710997d865d2");
    }
    let s = &mut b[4096..];
    be16(s, 6, 1);
    put(s, 8, b"aes");
    put(s, 40, b"xts-plain64");
    put(s, 72, b"sha256");
    be32(s, 104, 64);
    be32(s, 108, 64);
    be32(s, 164, 5000);
    let s = &mut b[65536..][..16384];
    be16(s, 6, 2);
    put(s, 8, &16384u64.to_be_bytes());
    put(s, 24, b"Vault");
    put(s, 72, b"sha256");
    put(s, 4096, b"{}");
    let checksum = Sha256::digest(&*s);
    put(s, 448, &checksum);
    let l = read(&b, 4096, true)?;
    assert_eq!(l.partitions.len(), 2);
    for p in &l.partitions {
        assert_eq!(p.kind, "header");
    }
    assert_eq!(l.partitions[0].filesystem.as_deref(), Some("LUKS1"));
    assert_eq!(l.partitions[0].size, 64 * 512);
    assert_eq!(l.partitions[1].filesystem.as_deref(), Some("LUKS2"));
    assert_eq!(l.partitions[1].size, 16384);
    assert_eq!(l.partitions[1].name, "Vault");
    assert_eq!(l.warnings.len(), 2);
    mbr(&mut b, 0x83, 8, 112);
    let l = read(&b, 512, false)?;
    assert_eq!(l.partitions[0].size, 112 * 512);
    assert_eq!(l.partitions[0].filesystem.as_deref(), Some("LUKS1"));
    assert!(l.warnings.is_empty());
    b[65536 + 448] ^= 1;
    b[4096 + 168] = b'?';
    b[..512].fill(0);
    assert!(read(&b, 512, true)?.partitions.is_empty());
    Ok(())
}

fn single(b: &[u8], fs: &str, n: u64) -> io::Result<()> {
    let l = read(b, 512, true)?;
    assert_eq!(l.partitions.len(), 1, "{fs}");
    let p = &l.partitions[0];
    assert_eq!(p.filesystem.as_deref(), Some(fs));
    assert_eq!(p.offset, 0);
    assert_eq!(p.size, n);
    Ok(())
}

#[test]
fn unix_superblocks_and_secondary_copies() -> io::Result<()> {
    let mut b = vec![0; 3 << 20];
    let s = &mut b[1024..];
    for (i, n) in [
        (0, 0xf2f52010),
        (8, 9),
        (12, 3),
        (16, 12),
        (20, 9),
        (36, 512),
        (48, 1),
    ] {
        le32(s, i, n);
    }
    b.copy_within(1024..1536, 5120);
    single(&b, "F2FS", 2 << 20)?;
    b.fill(0);
    let s = &mut b[32768..];
    put(s, 0, b"JFS1");
    for (i, n) in [
        (4, 2),
        (8, 2048),
        (16, 4096),
        (24, 512),
        (32, 8192),
        (72, 4),
        (80, 1),
    ] {
        le32(s, i, n);
    }
    le16(s, 20, 12);
    le16(s, 28, 9);
    b.copy_within(32768..33280, 65536);
    single(&b, "JFS", (1 << 20) + 5 * 4096)?;
    b.fill(0);
    let s = &mut b[65536..];
    le32(s, 0, 512);
    le32(s, 4, 10);
    le32(s, 8, 63);
    le16(s, 44, 4096);
    le16(s, 50, 1);
    put(s, 52, b"ReIsEr2Fs");
    single(&b, "ReiserFS", 2 << 20)?;
    for version2 in [false, true] {
        b.fill(0);
        let at = if version2 { 65536 } else { 8192 };
        let s = &mut b[at..];
        let write32 = if version2 { le32 } else { be32 };
        write32(s, 44, 2);
        write32(s, 48, 4096);
        write32(s, 52, 1024);
        write32(s, 56, 4);
        write32(s, 144, 0x12345);
        if version2 {
            le64(s, 1000, 65536);
            le64(s, 1080, 1024);
            le32(s, 1372, 0x19540119);
        } else {
            be32(s, 36, 1024);
            be32(s, 1372, 0x11954);
        }
        b.copy_within(at..at + 2048, at + 262144);
        single(&b, if version2 { "UFS2" } else { "UFS1" }, 1 << 20)?;
    }
    Ok(())
}

#[test]
fn additional_formats_validate_offsets_duplicate_fields_and_lengths() -> io::Result<()> {
    let mut b = vec![0; 128 * 1024];
    let s = &mut b[32768..];
    put(s, 0, b"\x01CD001\x01");
    le32(s, 80, 64);
    be32(s, 84, 64);
    le16(s, 128, 2048);
    be16(s, 130, 2048);
    single(&b, "ISO9660", 131072)?;
    be32(&mut b, 32768 + 84, 63);
    assert!(read(&b, 512, true)?.partitions.is_empty());
    b.fill(0);
    be32(&mut b, 1024, 1);
    be32(&mut b, 1028, 7);
    put(&mut b, 16384 - 10, b"SWAPSPACE2");
    single(&b, "Linux swap", 131072)?;
    b.fill(0);
    let s = &mut b[512..1024];
    put(s, 0, b"LABELONE");
    le64(s, 8, 1);
    le32(s, 20, 32);
    put(s, 24, b"LVM2 001");
    s[32..64].fill(b'B');
    le64(s, 64, 131072);
    let mut crc = 0xf597a6cf_u32;
    for &v in &s[20..] {
        crc ^= v as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 == 1 { 0xedb88320 } else { 0 };
        }
    }
    le32(s, 16, crc);
    single(&b, "LVM2", 131072)?;
    b[512 + 16] ^= 1;
    assert!(read(&b, 512, true)?.partitions.is_empty());
    b.fill(0);
    let s = &mut b[512..];
    for (i, n) in [
        (32, 0x42465331),
        (40, 1024),
        (44, 10),
        (48, 128),
        (56, 32),
        (68, 0xdd121031),
        (112, 0x15b6830e),
    ] {
        le32(s, i, n);
    }
    single(&b, "BeFS", 131072)?;
    b.fill(0);
    put(&mut b, 3, b"ReFS");
    put(&mut b, 16, b"FSRS");
    le64(&mut b, 24, 256);
    le32(&mut b, 32, 512);
    le32(&mut b, 36, 8);
    single(&b, "ReFS", 131072)?;
    b.fill(0);
    le32(&mut b, 0, 0x28cd3d45);
    le32(&mut b, 4, 131072);
    put(&mut b, 16, b"Compressed ROMFS");
    single(&b, "cramfs", 131072)?;
    b.fill(0);
    put(&mut b, 0, b"WBFS");
    be32(&mut b, 4, 256);
    b[8] = 9;
    b[9] = 15;
    single(&b, "WBFS", 131072)?;
    Ok(())
}

#[test]
fn tiny_images_and_adversarial_counts_are_bounded() -> io::Result<()> {
    for len in [0, 1, 511, 512, 513, 1024, 1535, 2048, 4095, 65535, 69631] {
        let b = vec![0xff; len];
        assert!(read(&b, 512, true)?.partitions.is_empty());
    }
    let mut b = vec![0; 512 * (4096 + 8)];
    for sector in b.as_chunks_mut::<512>().0 {
        put(sector, 0, b"WBFS");
        be32(sector, 4, 8);
        sector[8] = 9;
        sector[9] = 15;
    }
    let err = read(&b, 512, true).unwrap_err();
    assert!(err.to_string().contains("too many volume candidates"));
    Ok(())
}

#[test]
fn dense_malformed_superblocks_cannot_amplify_checksum_work() {
    let mut b = vec![0; 128 * 1024];
    for s in b.as_chunks_mut::<512>().0 {
        le64(s, 8, 1);
        le32(s, 24, 0x80000001);
        put(s, 32, b"NXSB");
        le32(s, 36, 65536);
        le64(s, 40, 8);
    }
    let err = read(&b, 512, true).unwrap_err();
    assert!(err.to_string().contains("checksum probes"));
}
