//! Generated disk and TestDisk-format log fixtures. The source files are
//! ordinary images. No native tools or devices are required.
use rescue::{
    Cancel,
    disk::{backup_index, load_backup, save_backup, save_headers},
};
use sha2::{Digest, Sha256};
use std::{fs, io};

fn put32(b: &mut [u8], at: usize, value: u32) {
    b[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn put64(b: &mut [u8], at: usize, value: u64) {
    b[at..at + 8].copy_from_slice(&value.to_le_bytes());
}
fn entry(b: &mut [u8], slot: usize, kind: u8, start: u32, count: u32) {
    let p = 446 + 16 * slot;
    b[p + 4] = kind;
    put32(b, p + 8, start);
    put32(b, p + 12, count);
    b[510..512].copy_from_slice(&[0x55, 0xaa]);
}
fn mbr(ss: usize) -> Vec<u8> {
    let mut b = vec![0; ss * 1024];
    entry(&mut b, 2, 0x83, 2, 260);
    b[446 + 32] = 0x80;
    entry(&mut b, 0, 0x0f, 300, 700);
    entry(&mut b[300 * ss..], 0, 0x07, 1, 260);
    entry(&mut b[300 * ss..], 1, 0x0f, 300, 400);
    entry(&mut b[600 * ss..], 0, 0x0c, 1, 260);
    b[2 * ss..3 * ss].fill(0x53);
    b[601 * ss..602 * ss].fill(0x66);
    let ntfs = &mut b[301 * ss..];
    ntfs[3..11].copy_from_slice(b"NTFS    ");
    ntfs[11..13].copy_from_slice(&(ss as u16).to_le_bytes());
    ntfs[13] = 1;
    put64(ntfs, 40, 259);
    put64(ntfs, 48, 4);
    ntfs[510..512].copy_from_slice(&[0x55, 0xaa]);
    b
}

fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

#[test]
fn mbr_active_slot_and_ebr_chain_roundtrip_after_table_loss() -> io::Result<()> {
    for ss in [512, 4096] {
        let d = tempfile::tempdir()?;
        let img = d.path().join("image");
        let dst = d.path().join("backup.log");
        let b = mbr(ss);
        fs::write(&img, &b)?;
        let c = Cancel::default();
        let hash = save_backup(&img, &dst, ss as u32, &c)?;
        let text = fs::read_to_string(&dst)?;
        assert_eq!(hash, digest(text.as_bytes()));
        assert_eq!(
            text.lines().skip(1).collect::<Vec<_>>(),
            [
                " 3 : start=        2, size=      260, Id=83, *",
                " 1 : start=      300, size=      700, Id=0F, E",
                " 5 : start=      301, size=      260, Id=07, L",
                " 6 : start=      600, size=      400, Id=0F, X",
                " 6 : start=      601, size=      260, Id=0C, L",
            ]
        );
        let sets = backup_index(&dst, &c)?;
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].entry, 1);
        assert_eq!(sets[0].partitions, 5);
        assert!(load_backup(&img, &dst, 1024, 1, &c).is_err());
        let current = load_backup(&img, &dst, ss as u32, 1, &c)?;
        assert_eq!(current.scheme, "MBR");
        assert_eq!(current.partitions.len(), 3);
        assert!(current.partitions[1].source.starts_with("EBR + backup"));
        assert!(!current.warnings.iter().any(|w| w.contains("Overlapping")));
        assert_eq!(fs::read(&img)?, b);
        let mut lost = b.clone();
        lost[..ss].fill(0);
        fs::write(&img, &lost)?;
        let layout = load_backup(&img, &dst, ss as u32, 1, &c)?;
        assert_eq!(layout.scheme, "unknown");
        let offsets: Vec<_> = layout.partitions.iter().map(|p| p.offset).collect();
        assert_eq!(offsets, [2, 301, 601].map(|p| (p * ss) as u64));
        assert_eq!(layout.partitions[1].filesystem.as_deref(), Some("NTFS"));
        assert_eq!(layout.partitions[1].size, (ss * 260) as u64);
        assert_eq!(fs::read(&img)?, lost);
        assert_eq!(fs::read_to_string(&dst)?, text);
    }
    Ok(())
}

#[test]
fn index_multi_set_crlf_and_merge_conflicting_candidates() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let img = d.path().join("image");
    let log = d.path().join("backup.log");
    let b = mbr(512);
    fs::write(&img, &b)?;
    fs::write(
        &log,
        concat!(
            "#1700000000 Disk unknown.dd\r\n",
            " 1 : start=  1000000, size=      128, Id=07, P\r\n",
            "#1700000010 Disk /path/image\u{202e}.dd\r\n",
            " 3 : start=        2, size=      260, Id=0B, *\r\n",
            " 0 : start=       75, size=      200, Id=83, D\r\n",
            " 0 : start=       75, size=      200, Id=83, D"
        ),
    )?;
    let c = Cancel::default();
    let index = backup_index(&log, &c)?;
    assert_eq!(index.len(), 2);
    assert_eq!(index[1].description, "Disk /path/image�.dd");
    assert_eq!(index[1].timestamp, 1700000010);
    for bad in [0, 1, 3] {
        assert!(load_backup(&img, &log, 512, bad, &c).is_err());
    }
    let layout = load_backup(&img, &log, 512, 2, &c)?;
    assert_eq!(layout.partitions.len(), 4);
    assert_eq!(layout.partitions[0].kind, "0x83");
    assert!(layout.partitions[1].source.contains(" D "));
    assert_eq!(layout.partitions[1].offset, 75 * 512);
    for warning in ["Conflicting", "Overlapping", "Repeated"] {
        assert!(layout.warnings.iter().any(|s| s.contains(warning)));
    }
    assert_eq!(fs::read(&img)?, b);
    Ok(())
}

#[test]
fn header_log_has_fixed_512_byte_description_and_only_requested_volume_bytes() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let img = d.path().join("image");
    let out = d.path().join("header.log");
    let c = Cancel::default();
    let b = mbr(4096);
    fs::write(&img, &b)?;
    let hash = save_headers(&img, &out, 4096, &c)?;
    let saved = fs::read(&out)?;
    assert_eq!(digest(&saved), hash);
    const STRIDE: usize = 257 * 512;
    assert_eq!(saved.len(), 3 * STRIDE);
    for (i, start) in [2, 301, 601].into_iter().enumerate() {
        let item = &saved[i * STRIDE..][..STRIDE];
        let nul = item[..512].iter().position(|&b| b == 0).unwrap();
        assert!(item[nul..512].iter().all(|&b| b == 0));
        let desc = std::str::from_utf8(&item[..nul]).unwrap();
        assert!(desc.contains([" 3 * Sys=83", " 5 L Sys=07", " 6 L Sys=0C"][i]));
        if i == 0 {
            assert_eq!(
                desc.lines().nth(1),
                Some(" 3 * Sys=83     0   0  3     0   4 10        260")
            );
        }
        assert_eq!(&item[512..], &b[start * 4096..][..256 * 512]);
    }
    assert!(backup_index(&out, &c).is_err());
    assert!(save_headers(&img, &out, 4096, &c).is_err());
    assert_eq!(fs::read(out)?, saved);
    assert_eq!(fs::read(img)?, b);
    Ok(())
}

#[test]
fn malformed_rows_bounds_and_table_errors_fail_closed() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let img = d.path().join("image");
    let dst = d.path().join("backup.log");
    let log = d.path().join("input.log");
    let c = Cancel::default();
    let mut b = mbr(512);
    // Valid but too short for the final header after two staged records.
    put32(&mut b, 600 * 512 + 446 + 12, 55);
    fs::write(&img, &b)?;
    assert!(save_headers(&img, &dst, 512, &c).is_err());
    assert!(!dst.exists());
    assert_eq!(fs::read_dir(d.path())?.count(), 1);
    // A cyclic chain must never be presented as a complete backup.
    entry(&mut b[600 * 512..], 1, 15, 300, 400);
    fs::write(&img, &b)?;
    assert!(save_backup(&img, &dst, 512, &c).is_err());
    assert!(!dst.exists());
    for row in [
        "junk",
        "1 : start=-1, size=1, Id=07, P",
        "1 : start=3, size=0, Id=07, P",
        "1 : start=3, size=3, Id=07, ?",
        "1 : start=3, size=3, Id=07, P\0",
        "1 : start=18446744073709551615, size=1, Id=07, P",
        "1 : start=1, size=18446744073709551616, Id=07, P",
        "1 : start=3, size=3, Id=007, P",
        "1 : start=3, size=3, Id=07, P, junk",
        "100 : start=3, size=3, Id=07, P",
    ] {
        fs::write(&log, format!("#123 test\n{row}\n"))?;
        assert!(backup_index(&log, &c).is_err(), "{row}");
    }
    fs::write(
        &log,
        "#123 test\n 1 : start=4503599627370496, size=1, Id=07, P\n",
    )?;
    assert!(load_backup(&img, &log, 4096, 1, &c).is_err());
    fs::write(&img, mbr(512))?;
    assert!(save_backup(&img, &log, 512, &c).is_err());
    c.cancel();
    assert!(save_backup(&img, &dst, 512, &c).is_err());
    assert!(backup_index(&log, &c).is_err());
    assert!(!dst.exists());
    Ok(())
}

// Primary GPT only. Each populated slot has a different starting LBA.
// The byte-format log has no field wide enough for GPT GUIDs.
fn gpt(slots: &[usize]) -> Vec<u8> {
    let mut image = vec![0; 512 * 384];
    let mut table = vec![0; 128 * 128];
    for (index, &slot) in slots.iter().enumerate() {
        let e = &mut table[128 * slot..][..128];
        e[..16].fill(0x33);
        e[16..32].fill((index + 1) as u8);
        put64(e, 32, (40 + index) as u64);
        put64(e, 40, (40 + index) as u64);
    }
    let h = &mut image[512..1024];
    h[..8].copy_from_slice(b"EFI PART");
    put32(h, 8, 0x10000);
    put32(h, 12, 92);
    put64(h, 24, 1);
    put64(h, 32, 383);
    put64(h, 40, 34);
    put64(h, 48, 350);
    put64(h, 72, 2);
    put32(h, 80, 128);
    put32(h, 84, 128);
    put32(h, 88, crc32fast::hash(&table));
    let hash = crc32fast::hash(&h[..92]);
    put32(h, 16, hash);
    image[1024..1024 + table.len()].copy_from_slice(&table);
    image
}

#[test]
fn gpt_slots_use_zero_type_and_oversized_log_never_publishes() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let img = d.path().join("image");
    let log = d.path().join("backup.log");
    let c = Cancel::default();
    fs::write(&img, gpt(&[4, 0, 99]))?;
    save_backup(&img, &log, 512, &c)?;
    let contents = fs::read_to_string(&log)?;
    assert_eq!(
        contents.lines().skip(1).collect::<Vec<_>>(),
        [
            " 5 : start=       40, size=        1, Id=00, P",
            " 1 : start=       41, size=        1, Id=00, P",
            " 0 : start=       42, size=        1, Id=00, P",
        ]
    );
    let layout = load_backup(&img, &log, 512, 1, &c)?;
    assert_eq!(layout.scheme, "GPT");
    assert_eq!(layout.partitions.len(), 3);
    assert_eq!(
        layout.partitions[0].kind,
        "33333333-3333-3333-3333-333333333333"
    );
    let large = d.path().join("too-large");
    fs::write(&img, gpt(&(0..128).collect::<Vec<_>>()))?;
    assert!(save_backup(&img, &large, 512, &c).is_err());
    assert!(!large.exists());
    // Rust can index multiple appended sets beyond the native loader's
    // single-buffer limit, even though each new export must fit that limit.
    fs::write(&log, contents.repeat(64))?;
    assert!(log.metadata()?.len() > 5120);
    assert_eq!(backup_index(&log, &c)?.len(), 64);
    Ok(())
}
