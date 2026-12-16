//! Small generated HFS+ and HFSX volumes. No mkfs, mount or platform privileges.
use super::*;
use std::fs;

const BASE: u64 = 1536;
const B: usize = 512;
const BLOCKS: usize = 91;
const DATA_BLOCKS: [usize; 10] = [16, 18, 20, 22, 24, 26, 28, 36, 40, 41];
const LEN: usize = 9 * B + 137;
const RESOURCE_ID: u64 = (1 << 32) + 17;

fn put16(b: &mut [u8], pos: usize, n: u16) {
    b[pos..pos + 2].copy_from_slice(&n.to_be_bytes());
}
fn put32(b: &mut [u8], pos: usize, n: u32) {
    b[pos..pos + 4].copy_from_slice(&n.to_be_bytes());
}
fn put64(b: &mut [u8], pos: usize, n: u64) {
    b[pos..pos + 8].copy_from_slice(&n.to_be_bytes());
}
fn fork(b: &mut [u8], pos: usize, size: usize, spans: &[(u32, u32)]) {
    put64(b, pos, size as u64);
    put32(b, pos + 12, spans.iter().map(|r| r.1).sum());
    for (i, &(start, count)) in spans.iter().take(8).enumerate() {
        put32(b, pos + 16 + 8 * i, start);
        put32(b, pos + 20 + 8 * i, count);
    }
}

fn tree(size: usize, keys: u16, records: Vec<Vec<u8>>) -> Vec<u8> {
    let mut bytes = vec![0; size * 2];
    let (h, leaf) = bytes.split_at_mut(size);
    h[8] = 1;
    put16(h, 10, 3);
    put16(h, 14, 1);
    put32(h, 16, 1);
    put32(h, 20, records.len() as u32);
    put32(h, 24, 1);
    put32(h, 28, 1);
    put16(h, 32, size as u16);
    put16(h, 34, keys);
    put32(h, 36, 2);
    put32(h, 52, 2);
    h[248] = 0xc0;
    for (i, offset) in [14, 120, 248, size - 8].into_iter().enumerate() {
        put16(h, size - 2 * (i + 1), offset as u16);
    }
    leaf[8] = 0xff;
    leaf[9] = 1;
    put16(leaf, 10, records.len() as u16);
    let mut offset = 14;
    put16(leaf, size - 2, 14);
    for (i, r) in records.iter().enumerate() {
        leaf[offset..offset + r.len()].copy_from_slice(r);
        offset += r.len();
        put16(leaf, size - 4 - i * 2, offset as u16);
    }
    bytes
}

fn entry(parent: u32, name: &str, kind: u16, id: u32) -> Vec<u8> {
    let key = 8 + 2 * name.encode_utf16().count();
    let mut raw = vec![
        0;
        key + match kind {
            1 => 88,
            2 => 248,
            _ => 10,
        }
    ];
    put16(&mut raw, 0, (key - 2) as u16);
    put32(&mut raw, 2, parent);
    put16(&mut raw, 6, ((key - 8) / 2) as u16);
    for (i, unit) in name.encode_utf16().enumerate() {
        put16(&mut raw, 8 + i * 2, unit);
    }
    put16(&mut raw, key, kind);
    if kind <= 2 {
        put32(&mut raw, key + 8, id);
    }
    raw
}

fn fixture(hfsx: bool) -> Vec<u8> {
    let mut image = vec![0; BASE as usize + B * BLOCKS];
    let v = &mut image[BASE as usize..];
    let h = &mut v[2 * B..3 * B];
    h[..4].copy_from_slice(if hfsx { b"HX\0\x05" } else { b"H+\0\x04" });
    put32(h, 4, 0x100);
    put32(h, 32, 4);
    put32(h, 36, 1);
    put32(h, 40, B as u32);
    put32(h, 44, BLOCKS as u32);
    put32(h, 48, 55);
    fork(h, 112, 12, &[(3, 1)]);
    fork(h, 192, 1024, &[(4, 2)]);
    fork(h, 272, 8192, &[(6, 10), (30, 6)]);
    let map = &mut v[3 * B..4 * B];
    for n in (0..16)
        .chain(30..36)
        .chain(DATA_BLOCKS)
        .chain([39, 44, 89, 90])
    {
        map[n / 8] |= 0x80 >> (n % 8);
    }

    let mut extent = vec![0; 76];
    put16(&mut extent, 0, 10);
    put32(&mut extent, 4, 17);
    put32(&mut extent, 8, 8);
    put32(&mut extent, 12, 40);
    put32(&mut extent, 16, 2);
    v[4 * B..6 * B].copy_from_slice(&tree(B, 10, vec![extent]));

    let mut file = entry(16, "Résumé 😇", 2, 17);
    let key = file.len() - 248;
    put16(&mut file, key + 42, 0x81a4);
    let spans: Vec<_> = DATA_BLOCKS.iter().map(|&n| (n as u32, 1)).collect();
    fork(&mut file, key + 88, LEN, &spans);
    fork(&mut file, key + 168, 700, &[(44, 1), (39, 1)]);
    let mut link = entry(2, "link", 2, 18);
    let key = link.len() - 248;
    put16(&mut link, key + 42, 0xa1ff);
    let mut compressed = entry(2, "compressed", 2, 19);
    let key = compressed.len() - 248;
    compressed[key + 41] = 0x20;

    let catalog = tree(
        4096,
        516,
        vec![
            entry(1, "Test", 1, 2),
            entry(2, "", 3, 0),
            compressed,
            entry(2, "Docs", 1, 16),
            entry(2, "empty", 2, 20),
            link,
            file,
        ],
    );
    // One catalog leaf spans two physically discontiguous extents.
    v[6 * B..16 * B].copy_from_slice(&catalog[..10 * B]);
    v[30 * B..36 * B].copy_from_slice(&catalog[10 * B..]);
    for (i, b) in DATA_BLOCKS.iter().enumerate() {
        v[b * B..(b + 1) * B].fill(i as u8);
    }
    v[44 * B..45 * B].fill(0xa1);
    v[39 * B..40 * B].fill(0x53);
    image
}

fn file_body(image: &[u8]) -> usize {
    let name = "Résumé 😇"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect::<Vec<_>>();
    let at = image
        .windows(name.len())
        .position(|part| part == name)
        .unwrap();
    at + name.len()
}

#[test]
fn round_trip_both_versions_and_forks() {
    for hfsx in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("disk.img");
        let image = fixture(hfsx);
        fs::write(&src, &image).unwrap();
        let cancel = Cancel::default();
        let mut rows = vec![];
        list(&src, BASE, &cancel, |e| rows.push(e)).unwrap();
        assert_eq!(rows.len(), 6);
        assert!(
            rows.iter()
                .any(|e| e.directory && e.path == "/Docs" && !e.recoverable)
        );
        let mut data: Vec<_> = (0..10u8).flat_map(|i| [i; B]).collect();
        data.truncate(LEN);
        let resource = [[0xa1; B].as_slice(), &[0x53; 700 - B]].concat();
        for (id, path, bytes) in [
            (17, "/Docs/Résumé 😇", data),
            (RESOURCE_ID, "/Docs/Résumé 😇/..namedfork/rsrc", resource),
            (20, "/empty", vec![]),
        ] {
            let row = rows.iter().find(|e| e.id == id).unwrap();
            assert!(row.recoverable && !row.deleted);
            assert_eq!(row.path, path);
            assert_eq!(row.size, bytes.len() as u64);
            let out = dir.path().join(id.to_string());
            assert_eq!(
                recover(&src, BASE, id, &out, &cancel).unwrap(),
                format!("{:x}", Sha256::digest(&bytes))
            );
            assert_eq!(
                recover(&src, BASE, id, &out, &cancel).unwrap_err().kind(),
                io::ErrorKind::AlreadyExists
            );
            assert_eq!(fs::read(&out).unwrap(), bytes);
        }
        let out = dir.path().join("bad");
        for id in [16, 18, 19, 0, (2 << 32) + 17, (1 << 32) + 20] {
            assert!(!rows.iter().any(|e| e.id == id && e.recoverable));
            assert!(recover(&src, BASE, id, &out, &cancel).is_err());
            assert!(!out.exists());
        }
        assert_eq!(fs::read(&src).unwrap(), image);
    }
}

#[test]
fn bitmap_runs_are_absolute_msb_first_and_skip_padding() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("image");
    let mut image = fixture(false);
    fs::write(&src, &image).unwrap();
    let cancel = Cancel::default();
    let mut runs = vec![];
    free_ranges(&src, BASE, &cancel, |start, len| {
        runs.push((start, len));
        Ok(())
    })
    .unwrap();
    let expected = [
        (17, 1),
        (19, 1),
        (21, 1),
        (23, 1),
        (25, 1),
        (27, 1),
        (29, 1),
        (37, 2),
        (42, 2),
        (45, 44),
    ];
    assert_eq!(
        runs,
        expected.map(|(n, len)| (BASE + n * B as u64, len * B as u64))
    );
    let err = free_ranges(&src, BASE, &cancel, |_, _| Err(io::Error::other("stop"))).unwrap_err();
    assert_eq!(err.to_string(), "stop");

    put32(&mut image, BASE as usize + 1024 + 48, 0);
    fs::write(&src, &image).unwrap();
    assert!(free_ranges(&src, BASE, &cancel, |_, _| panic!("inconsistent bitmap")).is_err());
}

#[test]
fn damaged_forks_are_unavailable_without_hiding_other_entries() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("image");
    let out = dir.path().join("output");
    let cancel = Cancel::default();
    for case in 0..9 {
        let mut image = fixture(false);
        let data = file_body(&image) + 88;
        match case {
            0 => put32(&mut image, data + 16, 92), // beyond the last block
            1 => put32(&mut image, data + 16, 18), // repeated data extent
            2 => put32(&mut image, data + 16, 30), // catalog overlap
            3 => put32(&mut image, data + 16, 17), // marked free
            4 => put32(&mut image, data + 16, 44), // resource overlap
            5 => put64(&mut image, data, u64::MAX),
            6 => put32(&mut image, data + 20, u32::MAX),
            7 => put32(&mut image, BASE as usize + 5 * B + 14 + 8, 7), // incorrect logical overflow key
            _ => put32(&mut image, BASE as usize + 5 * B + 14 + 12, 90), // overflow past end
        }
        fs::write(&src, &image).unwrap();
        let mut rows = vec![];
        list(&src, BASE, &cancel, |e| rows.push(e)).unwrap();
        assert!(rows.iter().any(|e| e.id == 17 && !e.recoverable));
        assert!(rows.iter().any(|e| e.id == 20 && e.recoverable));
        assert!(recover(&src, BASE, 17, &out, &cancel).is_err());
        assert!(!out.exists());
    }
}

#[test]
fn reject_corrupt_nodes_reserved_bitmap_and_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("image");
    let cancel = Cancel::default();
    let base = BASE as usize;
    for case in 0..5 {
        let mut image = fixture(false);
        match case {
            0 => put32(&mut image, base + 14 * B, 1), // leaf self-loop
            1 => put16(&mut image, base + 36 * B - 4, u16::MAX), // bad record offset
            2 => put16(&mut image, base + 6 * B + 32, 7),
            3 => image[base + 3 * B] &= 0xfe, // unallocated catalog block
            _ => image.truncate(image.len() - 1),
        }
        fs::write(&src, &image).unwrap();
        assert!(list(&src, BASE, &cancel, |_| {}).is_err());
        assert!(recover(&src, BASE, 17, &dir.path().join("out"), &cancel).is_err());
    }
    fs::write(&src, fixture(true)).unwrap();
    assert!(list(&src, u64::MAX, &cancel, |_| {}).is_err());
    let mut calls = 0;
    assert!(
        list(&src, BASE, &cancel, |_| {
            calls += 1;
            cancel.cancel()
        })
        .is_err()
    );
    assert_eq!(calls, 1);
    assert!(recover(&src, BASE, 17, &dir.path().join("out"), &cancel).is_err());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn free_run_crosses_bitmap_page_and_extent_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("map");
    let mut raw = [0; 80];
    fork(&mut raw, 0, 8195, &[(1, 16), (0, 1)]);
    let mut bytes = vec![0xff; 17 * B];
    for bit in 65530..65543 {
        let index = (B + bit / 8) % bytes.len();
        bytes[index] &= !(0x80 >> (bit % 8));
    }
    fs::write(&src, &bytes).unwrap();
    let len = bytes.len() as u64;
    let map = Fork::parse(&raw, 6, DATA, B as u64, len, &Overflow::new()).unwrap();
    let mut bitmap = Bitmap::new(map, B as u64, 65555).unwrap();
    let cancel = Cancel::default();
    let snapshot = Snapshot::open(&src).unwrap();
    let image = View::new(&snapshot.file, 0, len, &cancel).unwrap();
    let mut runs = Vec::new();
    bitmap
        .free_ranges(&image, BASE, 13, |start, count| {
            runs.push((start, count));
            Ok(())
        })
        .unwrap();
    assert_eq!(runs, [(BASE + 65530 * 512, 13 * 512)]);
    assert!(bitmap.allocated(&image, &(0..65530 * 512)).unwrap());
    assert!(!bitmap.allocated(&image, &(0..65531 * 512)).unwrap());
    assert!(
        bitmap
            .allocated(&image, &(65543 * 512..65555 * 512))
            .unwrap()
    );
}

#[test]
fn malformed_directory_graph_cannot_loop_or_ambiguate_a_file_id() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("disk.img");
    let mut image = fixture(false);
    let folder = image.windows(8).position(|w| w == b"\0D\0o\0c\0s").unwrap();
    put32(&mut image, folder - 6, 16);
    fs::write(&src, &image).unwrap();
    let cancel = Cancel::default();
    assert!(list(&src, BASE, &cancel, |_| {}).is_err());
    put32(&mut image, folder - 6, 2);
    put32(&mut image, folder + 8 + 8, 17);
    fs::write(&src, &image).unwrap();
    assert!(list(&src, BASE, &cancel, |_| {}).is_err());
    assert!(recover(&src, BASE, 17, &dir.path().join("out"), &cancel).is_err());
}

#[test]
fn replay_repairs_a_catalog_leaf_before_browsing_and_export() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("original.img");
    let dst = dir.path().join("replayed.img");
    let out = dir.path().join("recovered");
    let mut image = fixture(false);
    let v = &mut image[BASE as usize..];
    // Reserve 45 for the journal info block and 46..89 for the journal.
    put32(v, 1024 + 4, 0x2000);
    put32(v, 1024 + 12, 45);
    put32(v, 1024 + 48, 11);
    for n in 45..89 {
        v[3 * B + n / 8] |= 0x80 >> (n % 8);
    }
    put32(v, 45 * B, 1);
    put64(v, 45 * B + 36, (46 * B) as u64);
    put64(v, 45 * B + 44, (43 * B) as u64);
    let h = &mut v[46 * B..47 * B];
    h[..4].copy_from_slice(b"JNLx");
    put32(h, 4, 0x12345678);
    put64(h, 8, 512);
    put64(h, 16, 1536);
    put64(h, 24, (43 * B) as u64);
    put32(h, 32, 512);
    put32(h, 36, 0x87990d2d);
    put32(h, 40, 512);
    let blh = &mut v[47 * B..48 * B];
    put16(blh, 0, 31);
    put16(blh, 2, 2);
    put32(blh, 4, 1024);
    put32(blh, 8, 0xffe0fbda);
    put64(blh, 32, 14);
    put32(blh, 40, 512);
    v.copy_within(14 * B..15 * B, 48 * B);
    v[14 * B..15 * B].fill(0);
    fs::write(&src, &image)?;
    let cancel = Cancel::default();
    assert!(list(&src, BASE, &cancel, |_| {}).is_err());
    let report = replay_journal(&src, &dst, BASE, &cancel)?;
    assert_eq!((report.blocks, report.transactions), (1, 1));
    let mut found = false;
    list(&dst, BASE, &cancel, |e| {
        found |= e.id == 17 && e.recoverable;
    })?;
    assert!(found);
    recover(&dst, BASE, 17, &out, &cancel)?;
    let expected: Vec<_> = (0..10u8).flat_map(|i| [i; B]).take(LEN).collect();
    assert_eq!(fs::read(out)?, expected);
    assert!(fs::read(src)? == image);
    Ok(())
}
