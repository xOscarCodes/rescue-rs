use super::*;
use crate::Cancel;
use std::io::Write;

fn put(b: &mut [u8], at: usize, bytes: &[u8]) {
    b[at..at + bytes.len()].copy_from_slice(bytes);
}

fn fields(b: &mut [u8], values: &[(usize, u32)]) {
    for &(at, value) in values {
        put(b, at, &value.to_le_bytes());
    }
}

fn check(key: &str, data: &[u8]) -> End {
    let mut file = tempfile::tempfile()?;
    file.write_all(b"prefix")?;
    file.write_all(data)?;
    boundary(
        key,
        &View::new(&file, 6, data.len() as u64, &Cancel::default())?,
    )
}

fn accepts(key: &str, b: &[u8], end: usize) {
    assert_eq!(check(key, b).unwrap(), Some(end as u64));
    // A short candidate must never certify a length beyond its range.
    match check(key, &b[..end - 1]) {
        Ok(x) => assert_eq!(x, None),
        Err(e) => assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof),
    }
}

#[test]
fn registry_checks_base_block_and_every_bin() {
    let mut b = vec![0; 16384];
    put(&mut b, 0, b"regf");
    fields(&mut b, &[(20, 1), (24, 5), (32, 1), (36, 32), (40, 8192)]);
    let checksum = b[..508]
        .as_chunks::<4>()
        .0
        .iter()
        .fold(0u32, |a, e| a ^ u32::from_le_bytes(*e));
    fields(
        &mut b,
        &[(508, checksum), (4104, 4096), (8196, 4096), (8200, 4096)],
    );
    put(&mut b, 4096, b"hbin");
    put(&mut b, 8192, b"hbin");
    put(&mut b, 4128, &(-88i32).to_le_bytes());
    put(&mut b, 4132, b"nk");
    accepts("reg", &b, 12288);
    for offset in [4, 28, 508, 4096, 4132, 8196, 8200] {
        b[offset] ^= 1;
        assert_eq!(check("reg", &b).unwrap(), None);
        b[offset] ^= 1;
    }
}

#[test]
fn win9x_walks_counted_blocks() {
    let mut b = vec![0; 8192];
    put(&mut b, 0, b"CREG");
    fields(
        &mut b,
        &[(4, 65536), (8, 1024), (16, 2), (1028, 3072), (4100, 2048)],
    );
    put(&mut b, 1024, b"RGDB");
    put(&mut b, 4096, b"RGDB");
    b[4110] = 1;
    accepts("reg", &b, 6144);
    b[4110] = 0;
    assert_eq!(check("reg", &b).unwrap(), None);
}

#[test]
fn innodb_checks_identity_page_types_and_trailers() {
    const PAGE: usize = 16384;
    let mut b = vec![0; 6 * PAGE];
    for (i, kind) in [8u16, 5, 3, 0x45bf].iter().enumerate() {
        put(&mut b, i * PAGE + 4, &(i as u32).to_be_bytes());
        put(&mut b, i * PAGE + 24, &kind.to_be_bytes());
        b[i * PAGE + 37] = 7;
    }
    b[41] = 7;
    b[49] = 5;
    put(&mut b, 0xc063, b"infimum");
    put(&mut b, 0xc070, b"supremum");
    b[23] = 11;
    b[PAGE - 1] = 11;
    accepts("ibd", &b, 5 * PAGE);
    b[57] = 0x15;
    assert_eq!(check("ibd", &b).unwrap(), None);
    b[PAGE - 5] = 11;
    accepts("ibd", &b, 5 * PAGE);
    b[PAGE + 37] = 6;
    assert_eq!(check("ibd", &b).unwrap(), None);
}

#[test]
fn myisam_checks_clean_state_and_base_layout() {
    let mut b = vec![0; 4096];
    put(&mut b, 0, b"\xfe\xfe\x07\x01");
    for (i, x) in [(6, 347u16), (8, 176), (10, 100), (12, 196), (14, 1)] {
        put(&mut b, i, &x.to_be_bytes());
    }
    b[18] = 1;
    b[21] = 1;
    put(&mut b, 60, &2048u64.to_be_bytes());
    put(&mut b, 196, &1024u64.to_be_bytes());
    accepts("myi", &b, 2048);
    b[26] = 2;
    assert_eq!(check("myi", &b).unwrap(), None);
    b[26] = 0;
    b[21] = 2;
    assert_eq!(check("myi", &b).unwrap(), None);
}

#[test]
fn single_table_definition_excludes_unwritten_reservations() {
    let mut b = vec![0; 2048];
    put(&mut b, 0, b"\xfe\x01\x0a\x09");
    for (i, x) in [
        (4, 21u16),
        (6, 89),
        (8, 1),
        (10, 1750),
        (14, 505),
        (16, 807),
        (55, 16),
        (85, 1417),
        (1417, 333),
        (1419, 333),
    ] {
        put(&mut b, i, &x.to_le_bytes());
    }
    accepts("myi", &b, 1750);
    b[1420] += 1;
    assert_eq!(check("myi", &b).unwrap(), None);
}

#[test]
fn filevault_stops_after_whole_blocks() {
    let mut b = vec![0; 16384];
    put(&mut b, 0, b"encrcdsa");
    b[11] = 2;
    put(&mut b, 52, &4096u32.to_be_bytes());
    put(&mut b, 56, &8192u64.to_be_bytes());
    put(&mut b, 64, &4096u64.to_be_bytes());
    accepts("sparseimage", &b, 12288);
    b[63] += 1;
    assert_eq!(check("sparseimage", &b).unwrap(), None);
    put(&mut b, 56, &(u64::MAX - 4095).to_be_bytes());
    assert_eq!(check("sparseimage", &b).unwrap(), None);
}

#[test]
fn parallels_handles_holes_in_logical_space_only() {
    let mut b = vec![0; 8192];
    put(&mut b, 0, b"WithoutFreeSpace");
    fields(
        &mut b,
        &[
            (16, 2),
            (20, 16),
            (24, 1),
            (28, 4),
            (32, 6),
            (36, 24),
            (48, 4),
            (64, 8),
            (80, 4),
        ],
    );
    accepts("hds", &b, 12 * 512);
    b[64] = 12;
    assert_eq!(check("hds", &b).unwrap(), None);
    b[64] = 4;
    assert_eq!(check("hds", &b).unwrap(), None);
}

#[test]
fn vmware_checks_redundant_grain_tables() {
    let mut b = vec![0; 40 * 512];
    put(&mut b, 0, b"KDMV");
    fields(
        &mut b,
        &[
            (4, 1),
            (8, 3),
            (12, 128),
            (20, 8),
            (28, 1),
            (36, 1),
            (44, 512),
            (48, 2),
            (56, 7),
            (64, 16),
            (2 * 512, 3),
            (7 * 512, 8),
            (3 * 512, 16),
            (8 * 512, 16),
        ],
    );
    put(&mut b, 73, b"\n \r\n");
    accepts("vmdk", &b, 24 * 512);
    b[8 * 512] = 24;
    assert_eq!(check("vmdk", &b).unwrap(), None);
    b[3 * 512] = 24;
    assert_eq!(check("vmdk", &b).unwrap(), None);
}

#[test]
fn cowd_checks_referenced_grains_fit() {
    let mut b = vec![0; 48 * 512];
    put(&mut b, 0, b"COWD");
    fields(
        &mut b,
        &[
            (4, 1),
            (12, 4096),
            (16, 4),
            (20, 4),
            (24, 1),
            (28, 41),
            (4 * 512, 5),
            (5 * 512, 37),
        ],
    );
    accepts("vmdk", &b, 41 * 512);
    // The highest referenced sector is unchanged by overlapping the
    // table, duplicating a grain, or moving the grain outside capacity.
    for alias in [5, 37] {
        b[5 * 512 + 4] = alias;
        assert_eq!(check("vmdk", &b).unwrap(), None);
    }
    b[5 * 512 + 4] = 0;
    b[5 * 512] = 0;
    b[5 * 512 + 4 * 1024] = 37;
    assert_eq!(check("vmdk", &b).unwrap(), None);
    b[5 * 512 + 4 * 1024] = 0;
    b[5 * 512] = 38;
    assert_eq!(check("vmdk", &b).unwrap(), None);
}

#[test]
fn qcow_requires_matching_maps() {
    const C: usize = 4096;
    let mut b = vec![0; 8 * C];
    put(&mut b, 0, b"QFI\xfb");
    for (i, x) in [(4, 3u32), (20, 12), (36, 1), (56, 1), (96, 4), (100, 104)] {
        put(&mut b, i, &x.to_be_bytes());
    }
    for (i, x) in [
        (24, 524288u64),
        (40, 12288),
        (48, 4096),
        (C, 8192),
        (3 * C, (1 << 63) + 16384),
        (4 * C, (1 << 63) + 20480),
    ] {
        put(&mut b, i, &x.to_be_bytes());
    }
    for i in 0..6 {
        b[2 * C + i * 2 + 1] = 1;
    }
    accepts("cow", &b, 6 * C);
    for i in [79, 2 * C + 1, 2 * C + 13, 4 * C, 4 * C + 7] {
        b[i] ^= 1;
        assert_eq!(check("cow", &b).unwrap(), None);
        b[i] ^= 1;
    }
}

#[test]
fn cancellation_propagates() {
    let cancel = Cancel::default();
    let file = tempfile::tempfile().unwrap();
    let v = View::new(&file, 0, 512, &cancel).unwrap();
    cancel.cancel();
    assert!(
        boundary("reg", &v)
            .unwrap_err()
            .to_string()
            .contains("cancelled")
    );
    assert_eq!(boundary("unknown", &v).unwrap(), None);
}

#[test]
fn xfs_agf_requires_unique_matching_agi() {
    let mut b = vec![0; 8192];
    put(&mut b, 0, b"XAGF");
    put(&mut b, 4096, b"XAGI");
    for i in [0, 4096] {
        b[i + 7] = 1;
        b[i + 11] = 3;
        b[i + 15] = 128;
    }
    b[19] = 4;
    b[23] = 5;
    b[4096 + 23] = 6;
    accepts("xfs", &b, 4096);
    b.copy_within(4096..4120, 512);
    assert_eq!(check("xfs", &b).unwrap(), None);
    b[4096 + 11] = 0;
    b[512 + 11] = 0;
    assert_eq!(check("xfs", &b).unwrap(), None);
}
