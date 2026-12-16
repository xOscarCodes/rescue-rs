//! Portable images exercise both ordinary partition probes and lost-volume scans.
use rescue::{
    Cancel,
    disk::{Layout, inspect},
};
use std::fs;

fn put(b: &mut [u8], offset: usize, bytes: &[u8]) {
    b[offset..offset + bytes.len()].copy_from_slice(bytes);
}

fn read(b: &[u8], sector: u32, deep: bool) -> Layout {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.img");
    fs::write(&path, b).unwrap();
    let layout = inspect(&path, sector, deep, &Cancel::default()).unwrap();
    assert_eq!(fs::read(path).unwrap(), b);
    layout
}

fn table(b: &mut [u8], start: usize, size: usize, sector: u32) {
    b[450] = 0x83; // No dependence on a particular MBR type code.
    put(b, 454, &(start as u32 / sector).to_le_bytes());
    put(b, 458, &(size as u32 / sector).to_le_bytes());
    put(b, 510, b"\x55\xaa");
}

fn check(volume: &[u8], sector: u32, fs: &str, name: &str, header: Option<u64>) {
    let mut image = vec![0; sector as usize];
    image.extend_from_slice(volume);
    let layout = read(&image, sector, true);
    assert_eq!(layout.partitions.len(), 1, "{fs}: {layout:?}");
    let p = &layout.partitions[0];
    assert_eq!(p.filesystem.as_deref(), Some(fs));
    assert_eq!(p.name, name);
    assert_eq!(p.offset, sector as u64);
    assert_eq!(p.size, header.unwrap_or(volume.len() as u64));
    assert_eq!(p.kind == "header", header.is_some());
    assert_eq!(layout.warnings.len(), usize::from(header.is_some()));

    table(&mut image, sector as usize, volume.len(), sector);
    for deep in [false, true] {
        let layout = read(&image, sector, deep);
        assert_eq!(layout.partitions.len(), 1, "{fs}: {layout:?}");
        let p = &layout.partitions[0];
        assert_eq!(p.filesystem.as_deref(), Some(fs));
        assert_eq!(p.size, volume.len() as u64);
        assert_eq!(p.name, name);
        assert!(layout.warnings.is_empty());
    }
}

fn reject(volume: &[u8]) {
    let layout = read(volume, 512, true);
    assert!(layout.partitions.is_empty(), "{layout:?}");
}

#[test]
fn os2_and_netware_boot_records_use_the_correct_sector_units() {
    let mut b = vec![0; 128 * 1024];
    put(&mut b, 1, b"Nw_PaRtItIoN");
    put(&mut b, 20, &32u32.to_le_bytes());
    check(&b, 4096, "NetWare", "", None);
    put(&mut b, 20, &0u32.to_le_bytes());
    reject(&b);

    b.fill(0);
    put(&mut b, 3, b"IBM  4.0");
    put(&mut b, 11, &512u16.to_le_bytes());
    put(&mut b, 32, &256u32.to_le_bytes());
    put(&mut b, 43, b"ARCHIVE    ");
    put(&mut b, 54, b"HPFS    ");
    put(&mut b, 510, b"\x55\xaa");
    check(&b, 4096, "HPFS", "ARCHIVE", None);
    put(&mut b, 54, b"        ");
    reject(&b); // A generic IBM boot sector alone is ambiguous.
    put(&mut b, 8192, &0xf995e849u32.to_le_bytes());
    check(&b, 512, "HPFS", "ARCHIVE", None);

    b.fill(0);
    put(&mut b, 11, &512u16.to_le_bytes());
    put(&mut b, 54, b"FAT     ");
    put(&mut b, 510, b"\x55\xaa");
    check(&b, 512, "OS/2 Boot Manager", "", Some(512));
    b[510] = 0;
    reject(&b);
}

#[test]
fn lvm1_versions_validate_status_and_extent_counts() {
    let mut b = vec![0; 1024 * 1024];
    put(&mut b, 0, b"HM");
    put(&mut b, 172, b"Volume\nGroup");
    for (at, x) in [
        (40, 508u32),
        (436, 1),
        (440, 2),
        (444, 2048),
        (452, 16),
        (456, 127),
        (460, 3),
    ] {
        put(&mut b, at, &x.to_le_bytes());
    }
    for version in [1u16, 2] {
        put(&mut b, 2, &version.to_le_bytes());
        check(&b, 512, "LVM1", "VolumeGroup", None);
    }
    for at in [2, 436, 440, 444, 448, 452, 456, 460] {
        let mut bad = b.clone();
        bad[at..at + 4].fill(0xff);
        reject(&bad);
    }
    b[172..300].fill(b'a');
    reject(&b);
}

#[test]
fn unix_headers_validate_geometry_and_do_not_guess_volume_sizes() {
    let mut b = vec![0; 256 * 1024];
    for big in [true, false] {
        let word = if big {
            u32::to_be_bytes
        } else {
            u32::to_le_bytes
        };
        let half = if big {
            u16::to_be_bytes
        } else {
            u16::to_le_bytes
        };
        let s = &mut b[512..1024];
        put(s, 0, &half(4));
        put(s, 4, &word(256));
        put(s, 438, b"system");
        put(s, 504, &word(0xfd187e20));
        put(s, 508, &word(2));
        check(&b, 512, "SysV4", "system", None);
        put(&mut b, 1020, &word(0));
        reject(&b);
    }

    b.fill(0);
    let s = &mut b[65536..];
    for (at, x) in [
        (0, 0x01161970u32),
        (4, 1),
        (16, 100),
        (24, 1802),
        (28, 1900),
        (36, 4096),
        (40, 12),
    ] {
        put(s, at, &x.to_be_bytes());
    }
    put(s, 160, b"cluster:shared");
    check(&b, 512, "GFS2", "cluster:shared", Some(65536 + 4096));
    b[65536 + 43] ^= 1;
    reject(&b);

    b.fill(0);
    put(&mut b, 8192, &0x2f5b007b10cu64.to_le_bytes());
    put(&mut b, 8200, &1u64.to_le_bytes());
    put(&mut b, 8208, &131072u64.to_le_bytes()); // Boot area, not the device size.
    check(&b, 4096, "ZFS", "", Some(16384));
    b[8200] = 2;
    reject(&b);
}

#[test]
fn reiser4_geometry_and_legacy_swap_page_map() {
    let mut b = vec![0; 256 * 1024];
    let s = &mut b[65536..];
    put(s, 0, b"ReIsEr4\0");
    put(s, 18, &4096u16.to_le_bytes());
    put(s, 36, b"data");
    put(s, 4096, &64u64.to_le_bytes());
    put(s, 4104, &19u64.to_le_bytes());
    put(s, 4112, &54u64.to_le_bytes());
    check(&b, 512, "Reiser4", "data", None);
    put(&mut b, 65536 + 4096, &u64::MAX.to_le_bytes());
    reject(&b);

    for page in [4096, 8192] {
        b.fill(0);
        let bytes = b.len() / page / 8;
        b[..bytes].fill(255);
        b[0] &= !1;
        put(&mut b, page - 10, b"SWAP-SPACE");
        check(&b, 512, "Linux swap v0", "", None);
        b[0] |= 1;
        reject(&b);
    }
}

#[test]
fn vmfs_backtracks_across_window_and_stays_within_each_partition() {
    const START: usize = (4 << 20) - 512;
    const SIZE: usize = 2 << 20;
    let mut b = vec![0; START + SIZE];
    let at = START + (1 << 20);
    put(&mut b, at, &0xc001d00du32.to_le_bytes());
    put(&mut b, at + 4, &5u32.to_le_bytes());
    put(&mut b, at + 512, &(SIZE as u64).to_le_bytes());
    check(&b[START..], 512, "VMFS", "", None);
    let l = read(&b, 512, true);
    assert_eq!(l.partitions[0].offset, START as u64);
    table(&mut b, START, 1 << 20, 512);
    assert!(read(&b, 512, false).partitions[0].filesystem.is_none());
    table(&mut b, START, (1 << 20) + 1024, 512);
    assert!(read(&b, 512, false).warnings[0].contains("larger"));
    b[at + 4] = 21;
    reject(&b[START..]);
}

// Sum independently generated words, including the last half word for an
// odd number of devices. The checksum field is still zero while building.
fn md_checksum(b: &mut [u8], field: usize, big: bool) {
    let mut sum = 0u64;
    for data in b.chunks(4) {
        let mut bytes = [0; 4];
        bytes[..data.len()].copy_from_slice(data);
        sum += if big {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        } as u64;
    }
    let sum = sum.wrapping_add(sum >> 32) as u32;
    put(
        b,
        field,
        &if big {
            sum.to_be_bytes()
        } else {
            sum.to_le_bytes()
        },
    );
}

fn md1(b: &mut [u8], at: usize) {
    let sectors = (b.len() / 512) as u64;
    let start = if at == 4096 { 32 } else { 0 };
    let end = if at > 4096 { at as u64 / 512 } else { sectors };
    let s = &mut b[at..];
    put(s, 0, &0xa92b4efcu32.to_le_bytes());
    put(s, 4, &1u32.to_le_bytes());
    put(s, 32, b"server:pool");
    put(s, 72, &1u32.to_le_bytes());
    put(s, 80, &(end - start - 8).to_le_bytes());
    put(s, 92, &2u32.to_le_bytes());
    put(s, 128, &start.to_le_bytes());
    put(s, 136, &(end - start).to_le_bytes());
    put(s, 144, &((at / 512) as u64).to_le_bytes());
    put(s, 220, &3u32.to_le_bytes());
    put(s, 258, &1u16.to_le_bytes());
    put(s, 260, &0xffffu16.to_le_bytes());
    md_checksum(&mut s[..262], 216, false);
}

#[test]
fn md1_placements_lengths_and_checksums() {
    const SIZE: usize = 512 * 1024;
    for (at, fs) in [
        (0, "Linux MD 1.1"),
        (4096, "Linux MD 1.2"),
        (SIZE - 8192, "Linux MD 1.0"),
    ] {
        let mut b = vec![0; SIZE];
        md1(&mut b, at);
        check(&b, 4096, fs, "server:pool", None);
        b[at + 260] ^= 1;
        reject(&b);
        b[at + 260] ^= 1;
        put(&mut b, at + 136, &u64::MAX.to_le_bytes());
        put(&mut b, at + 216, &[0; 4]);
        md_checksum(&mut b[at..at + 262], 216, false);
        reject(&b);
    }
}

#[test]
fn md090_at_the_aligned_end_in_either_byte_order() {
    for big in [false, true] {
        let word = if big {
            u32::to_be_bytes
        } else {
            u32::to_le_bytes
        };
        let mut b = vec![0; 128 * 1024];
        let s = &mut b[65536..];
        for (at, value) in [
            (0, 0xa92b4efc),
            (8, 90),
            (28, 1),
            (32, 64),
            (36, 2),
            (40, 2),
            (44, 7),
        ] {
            put(s, at, &word(value));
        }
        md_checksum(&mut s[..4096], 152, big);
        check(&b, 512, "Linux MD 0.90", "md7", None);
        b[65536 + 4095] ^= 1;
        reject(&b);
    }
}

#[test]
fn padded_cramfs_uses_the_root_inode_to_find_the_boot_padding() {
    for pad in [0, 512] {
        let mut b = vec![0; 8192];
        let s = &mut b[pad..];
        put(s, 0, &0x28cd3d45u32.to_le_bytes());
        put(s, 4, &8192u32.to_le_bytes());
        put(s, 16, b"Compressed ROMFS");
        put(s, 48, b"ROM");
        put(s, 64, &0x41edu16.to_le_bytes());
        put(s, 68, &16u32.to_le_bytes());
        put(s, 72, &(((pad as u32 + 76) / 4) << 6).to_le_bytes());
        check(&b, 512, "cramfs", "ROM", None);
    }
}

#[test]
fn ufs2_location_controls_label_and_replica_checks() {
    for at in [8192, 65536] {
        let mut b = vec![0; 512 * 1024];
        let s = &mut b[at..];
        for (offset, value) in [
            (44, 2u32),
            (48, 4096),
            (52, 1024),
            (56, 4),
            (144, 321),
            (1372, 0x19540119),
        ] {
            put(s, offset, &value.to_be_bytes());
        }
        put(s, 212, b"/usr");
        put(s, 1000, &(at as u64).to_be_bytes());
        put(s, 1080, &512u64.to_be_bytes());
        check(&b, 512, "UFS2", "/usr", None);
        b.copy_within(at..at + 2048, at + 131072);
        b.resize(1024 * 1024, 0); // both would fit
        assert_eq!(read(&b, 512, true).partitions.len(), 1);
    }
}

#[test]
fn mirrored_filesystem_and_end_metadata_share_a_start() {
    let mut b = vec![0; 512 + 512 * 1024];
    let volume = &mut b[512..];
    md1(volume, 512 * 1024 - 8192);
    put(volume, 0, b"XFSB");
    put(volume, 4, &4096u32.to_be_bytes());
    put(volume, 8, &120u64.to_be_bytes());

    let layout = read(&b, 512, true);
    assert_eq!(layout.partitions.len(), 2);
    assert!(layout.partitions.iter().all(|p| p.offset == 512));
    assert!(layout.warnings.iter().any(|w| w.contains("overlap")));

    table(&mut b, 512, 512 * 1024, 512);
    for deep in [false, true] {
        let layout = read(&b, 512, deep);
        assert_eq!(layout.partitions.len(), 1);
        assert_eq!(
            layout.partitions[0].filesystem.as_deref(),
            Some("Linux MD 1.0")
        );
    }
}

#[test]
fn md_tail_padding_and_truncated_labels_do_not_invent_extra_starts() {
    let mut b = vec![0; 512 + 192 * 1024 + 1024];
    table(&mut b, 512, 192 * 1024 + 1024, 512);
    let start = 512 + 128 * 1024;
    let s = &mut b[start..];
    for (at, value) in [(0, 0xa92b4efcu32), (8, 90), (32, 64), (36, 2), (40, 2)] {
        put(s, at, &value.to_le_bytes());
    }
    md_checksum(&mut s[..4096], 152, false);
    let layout = read(&b, 512, true);
    assert_eq!(layout.partitions.len(), 1);
    assert_eq!(layout.partitions[0].size, 192 * 1024 + 1024);
    assert_eq!(
        layout.partitions[0].filesystem.as_deref(),
        Some("Linux MD 0.90")
    );

    reject(&b[start..]);
    reject(&b[512..start + 4095]);
    reject(&b[512..start + 4096]); // reserved tail is truncated
}

#[test]
fn dense_invalid_md_labels_charge_the_overlapping_probe_limit() {
    let mut b = vec![0; 1024 * 1024];
    for s in b.as_chunks_mut::<512>().0 {
        for (at, value) in [(0, 0xa92b4efcu32), (8, 90), (32, 64), (36, 2), (40, 2)] {
            put(s, at, &value.to_le_bytes());
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dense.img");
    fs::write(&path, b).unwrap();
    let err = inspect(&path, 512, true, &Cancel::default()).unwrap_err();
    assert!(err.to_string().contains("checksum probes"));
}
