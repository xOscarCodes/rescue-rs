//! Construct the relevant on-disk structures directly for deterministic tests.
//! The optional ntfs_3g_roundtrip test also uses a native filesystem formatter.
use super::*;
use std::{fs, process::Command};

const BASE: usize = 777;
const SECTOR: usize = 512;
const RECORD: usize = 1024;
const CLUSTERS: usize = 256;
const MAP: usize = 72;
const MIRROR: usize = 120;
const NAME: u32 = 0x30;

fn put16(b: &mut [u8], at: usize, v: u16) {
    b[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn put64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}
fn reference(id: u64) -> u64 {
    id | (1 << 48)
}
fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn resident(ty: u32, name: &str, content: &[u8]) -> Vec<u8> {
    let name = utf16(name);
    let start = (24 + name.len()).next_multiple_of(8);
    let mut a = vec![0; (start + content.len()).next_multiple_of(8)];
    put32(&mut a, 0, ty);
    a[9] = (name.len() / 2) as u8;
    put16(&mut a, 10, 24);
    put32(&mut a, 16, content.len() as u32);
    put16(&mut a, 20, start as u16);
    a[24..24 + name.len()].copy_from_slice(&name);
    a[start..start + content.len()].copy_from_slice(content);
    a
}

fn name(parent: u64, s: &str) -> Vec<u8> {
    let mut n = vec![0; 66];
    put64(&mut n, 0, reference(parent));
    let units = utf16(s);
    n[64] = (units.len() / 2) as u8;
    n[65] = 1;
    n.extend(units);
    resident(NAME, "", &n)
}

fn mapped(flags: u16, clusters: u64, size: u64, init: u64, pairs: &[u8]) -> Vec<u8> {
    let start = if flags == 0 { 64 } else { 72 };
    let mut a = vec![0; (start + pairs.len()).next_multiple_of(8)];
    put32(&mut a, 0, DATA);
    a[8] = 1;
    put16(&mut a, 12, flags);
    put64(&mut a, 24, clusters - 1);
    put16(&mut a, 32, start as u16);
    if flags == 1 {
        a[34] = 4;
    }
    put64(&mut a, 40, clusters * 512);
    put64(&mut a, 48, size);
    put64(&mut a, 56, init);
    if flags != 0 {
        put64(&mut a, 64, if flags == 1 { 512 } else { 1536 });
    }
    a[start..start + pairs.len()].copy_from_slice(pairs);
    a
}

fn record(id: u32, flags: u16, base: u64, attributes: Vec<Vec<u8>>) -> Vec<u8> {
    let mut r = vec![0; RECORD];
    r[..4].copy_from_slice(b"FILE");
    put16(&mut r, 4, 48);
    put16(&mut r, 6, 3);
    put16(&mut r, 16, 1);
    put16(&mut r, 20, 56);
    put16(&mut r, 22, flags);
    put32(&mut r, 28, RECORD as u32);
    put64(&mut r, 32, base);
    put32(&mut r, 44, id);
    let mut offset = 56;
    for (instance, mut a) in attributes.into_iter().enumerate() {
        let len = a.len();
        put32(&mut a, 4, len as u32);
        put16(&mut a, 14, instance as u16);
        r[offset..offset + len].copy_from_slice(&a);
        offset += len;
    }
    put32(&mut r, offset, u32::MAX);
    put32(&mut r, 24, offset as u32 + 8);
    put16(&mut r, 48, 0x1234);
    for (i, pos) in [510, 1022].into_iter().enumerate() {
        r.copy_within(pos..pos + 2, 50 + i * 2);
        put16(&mut r, pos, 0x1234);
    }
    r
}

// Split the table halfway through a resident file to exercise cross-run reads.
fn at(id: usize, byte: usize) -> usize {
    let logical = id * RECORD + byte;
    BASE + logical + SECTOR * if logical < 35 * SECTOR { 4 } else { 15 }
}
fn install(v: &mut [u8], r: Vec<u8>) {
    let id = le32(&r, 44) as usize;
    for (i, byte) in r.into_iter().enumerate() {
        v[at(id, i)] = byte;
    }
}

fn file_reference(ty: u32, owner: u64, vcn: u64, instance: u16) -> [u8; 32] {
    let mut entry = [0; 32];
    put32(&mut entry, 0, ty);
    put16(&mut entry, 4, 32);
    entry[7] = 26;
    put64(&mut entry, 8, vcn);
    put64(&mut entry, 16, reference(owner));
    put16(&mut entry, 24, instance);
    entry
}
fn payload() -> Vec<u8> {
    (0..600).map(|i| (i % 251) as u8).collect()
}

fn fixture() -> Vec<u8> {
    let mut v = vec![0; BASE + SECTOR * CLUSTERS];
    let boot = &mut v[BASE..];
    boot[3..11].copy_from_slice(b"NTFS    ");
    put16(boot, 11, 512);
    boot[13] = 1;
    put64(boot, 40, CLUSTERS as u64);
    put64(boot, 48, 4);
    put64(boot, 56, MIRROR as u64);
    boot[64] = 246;
    put16(boot, 510, 0xaa55);

    let table = mapped(0, 48, 24576, 24576, &[0x11, 35, 4, 0x11, 13, 46, 0]);
    let mut bits = [0u8; 8];
    for id in [0, 6, 16, 19, 20, 21, 22, 23] {
        bits[id / 8] |= 1 << (id % 8);
    }
    install(
        &mut v,
        record(0, 1, 0, vec![table, resident(BITMAP, "", &bits)]),
    );
    v.copy_within(at(0, 0)..at(1, 0), BASE + MIRROR * SECTOR);
    install(
        &mut v,
        record(
            6,
            1,
            0,
            vec![mapped(0, 1, 32, 32, &[0x11, 1, MAP as u8, 0])],
        ),
    );
    for id in (4..39)
        .chain(50..63)
        .chain([0, MAP, 93, 94, 103, MIRROR, MIRROR + 1])
    {
        v[BASE + MAP * SECTOR + id / 8] |= 1 << (id % 8);
    }
    install(&mut v, record(16, 3, 0, vec![name(5, "Docs")]));
    let mut alias = name(16, "PLAN~1");
    alias[24 + 65] = 2;
    install(
        &mut v,
        record(
            17,
            0,
            0,
            vec![
                alias,
                name(16, "plan🦉"),
                resident(DATA, "", &payload()),
                resident(DATA, "note", b"alternate"),
            ],
        ),
    );
    let runs = &[0x11, 2, 101, 0x01, 1, 0x11, 1, 246, 0];
    install(
        &mut v,
        record(
            18,
            0,
            0,
            vec![name(16, "old.dat"), mapped(0x8000, 4, 1970, 1700, runs)],
        ),
    );
    for id in [91, 93, 94, 101, 102] {
        v[BASE + id * SECTOR..BASE + (id + 1) * SECTOR].fill(id as u8);
    }
    let comp = mapped(1, 16, 5000, 5000, &[0x11, 1, 103, 0x01, 15, 0]);
    install(&mut v, record(19, 1, 0, vec![name(5, "compressed"), comp]));
    let at = BASE + 103 * SECTOR;
    // Two 4096-byte LZNT1 chunks, each one literal then a 4095-byte repeat.
    v[at..at + 12].copy_from_slice(&[3, 0xb0, 2, b'X', 0xfc, 15, 3, 0xb0, 2, b'Y', 0xfc, 15]);
    let list = [
        file_reference(NAME, 20, 0, 1),
        file_reference(DATA, 20, 0, 2),
        file_reference(DATA, 21, 1, 0),
    ]
    .concat();
    let mut head = mapped(0, 2, 800, 800, &[0x11, 1, 93, 0]);
    put64(&mut head, 24, 0);
    let mut tail = mapped(0, 2, 0, 0, &[0x11, 1, 94, 0]);
    put64(&mut tail, 16, 1);
    install(
        &mut v,
        record(
            20,
            1,
            0,
            vec![resident(LIST, "", &list), name(5, "split"), head],
        ),
    );
    install(&mut v, record(21, 1, reference(20), vec![tail]));
    install(&mut v, record(22, 3, 0, vec![name(23, "dir1")]));
    install(&mut v, record(23, 3, 0, vec![name(22, "dir2")]));
    v
}

fn scan(image: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = vec![];
    list(image, BASE as u64, &Cancel::default(), |e| entries.push(e))?;
    Ok(entries)
}
fn exported(image: &Path, base: u64, id: u64, expected: &[u8]) {
    let out = image.with_extension(format!("out-{id}"));
    let hash = recover(image, base, id, &out, &Cancel::default()).unwrap();
    assert_eq!(hash, format!("{:x}", Sha256::digest(expected)));
    assert_eq!(fs::read(&out).unwrap(), expected);
}
#[test]
fn fragmented_mft_fixups_sparse_tail_streams_and_extensions() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("volume");
    let v = fixture();
    fs::write(&image, &v).unwrap();
    let rows = scan(&image).unwrap();
    assert_eq!(rows.len(), 8);
    assert!(rows[0].directory && !rows[0].recoverable);
    assert_eq!(rows[1].path, "/Docs/plan🦉");
    assert!(rows[1].deleted && rows[1].recoverable);
    assert_eq!(rows[2].path, "/Docs/plan🦉:note");
    assert!(rows[3].deleted && rows[3].recoverable && rows[3].size == 1970);
    assert!(rows[6].path.starts_with("/[orphan-"));
    exported(&image, BASE as u64, 17, &payload());
    exported(&image, BASE as u64, (1 << 32) | 17, b"alternate");
    let sparse = [
        vec![101; 512],
        vec![102; 512],
        vec![0; 512],
        vec![91; 164],
        vec![0; 270],
    ]
    .concat();
    exported(&image, BASE as u64, 18, &sparse);
    exported(
        &image,
        BASE as u64,
        19,
        &[vec![b'X'; 4096], vec![b'Y'; 904]].concat(),
    );
    exported(
        &image,
        BASE as u64,
        20,
        &[vec![93; 512], vec![94; 288]].concat(),
    );
    assert_eq!(fs::read(&image).unwrap(), v);
}

#[test]
fn allocation_mismatches_are_refused_even_for_resident_records() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("volume");
    let mut v = fixture();
    v[BASE + MAP * SECTOR + 91 / 8] |= 1 << (91 % 8); // reused deleted cluster
    v[BASE + MAP * SECTOR + 94 / 8] &= !(1 << (94 % 8)); // free live cluster
    let bitmap = at(0, 56 + 72 + 24);
    v[bitmap + 2] |= 2; // deleted resident record now marked allocated
    fs::write(&image, v).unwrap();
    let entries = scan(&image).unwrap();
    for id in [17, 18, 20] {
        assert!(!entries.iter().find(|e| e.id == id).unwrap().recoverable);
        assert!(
            recover(
                &image,
                BASE as u64,
                id,
                &dir.path().join("out"),
                &Cancel::default()
            )
            .is_err()
        );
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn mirror_bootstrap_and_torn_records() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("volume");
    let mut v = fixture();
    v[at(0, 510)] ^= 1;
    v[at(17, 1022)] ^= 1;
    v[at(21, 16)] ^= 1; // stale extension sequence
    fs::write(&image, &v).unwrap();
    let entries = scan(&image).unwrap();
    assert!(entries.iter().any(|e| e.id == 18));
    assert!(!entries.iter().any(|e| e.id == 17 || e.id == 20));
    v[BASE + MIRROR * SECTOR + 510] ^= 1;
    fs::write(&image, &v).unwrap();
    assert!(scan(&image).is_err());
}

#[test]
fn reject_malformed_runlists_encryption_and_broken_compression() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("volume");
    let out = dir.path().join("out");
    let mut v = fixture();
    for runs in [
        &[0x11, 2, 110, 0x11, 2, 255, 0][..], // physical overlap
        &[0x11, 4, 255, 0],                   // negative LCN
        &[0x21, 4, 255, 0, 0],                // beyond volume
        &[0x11, 0, 93, 0],                    // zero run
        &[0x18, 255, 255, 255, 255, 255, 255, 255, 255, 1, 0],
        &[0x99, 4, 94, 0], // invalid width
        &[0x01, 4, 0],     // hole without sparse flag
    ] {
        install(
            &mut v,
            record(
                18,
                0,
                0,
                vec![name(5, "bad"), mapped(0, 4, 1800, 1800, runs)],
            ),
        );
        fs::write(&image, &v).unwrap();
        assert!(recover(&image, BASE as u64, 18, &out, &Cancel::default()).is_err());
    }
    let mut encrypted = resident(DATA, "", b"secret");
    put16(&mut encrypted, 12, 0x4000);
    install(
        &mut v,
        record(17, 0, 0, vec![name(5, "encrypted"), encrypted]),
    );
    v[BASE + 103 * SECTOR + 2] = 1; // back reference without earlier output
    fs::write(&image, &v).unwrap();
    for id in [16, 17, 19, 21, u64::MAX] {
        assert!(recover(&image, BASE as u64, id, &out, &Cancel::default()).is_err());
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn cancellation_snapshot_and_noclobber() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("volume");
    let out = dir.path().join("out");
    fs::write(&image, fixture()).unwrap();
    fs::write(&out, b"keep").unwrap();
    let cancel = Cancel::default();
    assert!(recover(&image, BASE as u64, 17, &out, &cancel).is_err());
    assert_eq!(fs::read(&out).unwrap(), b"keep");
    assert!(list(&image, BASE as u64, &cancel, |_| cancel.cancel()).is_err());
    assert!(recover(&image, BASE as u64, 18, &dir.path().join("cancel"), &cancel).is_err());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    assert!(
        list(&image, BASE as u64, &Cancel::default(), |e| {
            if e.id == 16 {
                fs::OpenOptions::new()
                    .append(true)
                    .open(&image)
                    .unwrap()
                    .write_all(&[0])
                    .unwrap();
            }
        })
        .unwrap_err()
        .to_string()
        .contains("changed")
    );
    assert!(list(&image, u64::MAX, &Cancel::default(), |_| {}).is_err());
}

#[test]
#[ignore = "requires mkntfs and ntfscp from NTFS-3G on PATH"]
fn ntfs_3g_roundtrip() {
    for sector in ["512", "4096"] {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("volume");
        fs::File::create(&image).unwrap().set_len(32 << 20).unwrap();
        assert!(
            Command::new("mkntfs")
                .args(["-CFQ", "-s", sector])
                .arg(&image)
                .status()
                .unwrap()
                .success()
        );
        let src = dir.path().join("src");
        let data = [payload().repeat(300), vec![0; 140000]].concat();
        fs::write(&src, &data).unwrap();
        assert!(
            Command::new("ntfscp")
                .arg(&image)
                .arg(&src)
                .arg("/test.bin")
                .status()
                .unwrap()
                .success()
        );
        let mut found = None;
        list(&image, 0, &Cancel::default(), |e| {
            if e.path == "/test.bin" {
                found = Some(e);
            }
        })
        .unwrap();
        let e = found.unwrap();
        assert!(e.recoverable && !e.deleted && !e.directory);
        exported(&image, 0, e.id, &data);
    }
}

#[test]
fn free_runs_use_absolute_offsets_and_ignore_bitmap_padding() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("volume");
    let mut v = fixture();
    put64(&mut v, BASE + 40, 253);
    fs::write(&image, v).unwrap();
    let mut found = Vec::new();
    free_ranges(&image, BASE as u64, &Cancel::default(), |at, len| {
        found.push((at, len));
        Ok(())
    })
    .unwrap();
    let expected = [
        (1, 4),
        (39, 50),
        (63, 72),
        (73, 93),
        (95, 103),
        (104, 120),
        (122, 253),
    ]
    .map(|(start, end)| (BASE as u64 + start * 512, (end - start) * 512));
    assert_eq!(found, expected);
    let err = free_ranges(&image, BASE as u64, &Cancel::default(), |_, _| {
        Err(io::Error::other("stop"))
    })
    .unwrap_err();
    assert_eq!(err.to_string(), "stop");
    let cancel = Cancel::default();
    let mut calls = 0;
    assert!(
        free_ranges(&image, BASE as u64, &cancel, |_, _| {
            calls += 1;
            cancel.cancel();
            Ok(())
        })
        .is_err()
    );
    assert_eq!(calls, 1);
}

#[test]
fn empty_file_uninitialized_mft_tail_and_invalid_geometry() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("volume");
    let mut v = fixture();
    install(
        &mut v,
        record(17, 0, 0, vec![name(5, "empty"), resident(DATA, "", b"")]),
    );
    put64(&mut v, at(0, 56 + 56), 22 * 1024);
    fs::write(&image, &v).unwrap();
    assert!(scan(&image).unwrap().iter().all(|e| e.id < 22));
    exported(&image, BASE as u64, 17, &[]);
    for (at, value) in [(3, 0), (13, 0), (13, 127), (64, 128), (511, 0)] {
        let mut broken = v.clone();
        broken[BASE + at] = value;
        fs::write(&image, broken).unwrap();
        assert!(scan(&image).is_err());
    }
    fs::write(&image, &v[..v.len() - 1]).unwrap();
    assert!(scan(&image).is_err());
}

#[test]
fn stream_and_file_labels_cannot_insert_new_lines_or_bidi_controls() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("image");
    let mut bytes = fixture();
    install(
        &mut bytes,
        record(
            17,
            0,
            0,
            vec![
                name(5, "a\u{2028}b\u{2066}.txt"),
                resident(DATA, "x\u{200f}y", b"data"),
            ],
        ),
    );
    fs::write(&path, &bytes)?;
    let mut labels = vec![];
    filesystem::list(&path, BASE as u64, &Cancel::default(), |f| {
        if f.id as u32 == 17 {
            labels.push(f.path);
        }
    })?;
    assert_eq!(labels, ["/a�b�.txt", "/a�b�.txt:x�y"]);
    Ok(())
}
