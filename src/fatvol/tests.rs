//! Portable fixtures, built independently of any host filesystem drivers.
use super::*;
use std::fs;

const BASE: usize = 1024;
const UNIT: usize = 512;
const LONG: &str = "Long name 📷 2024.txt";

fn put16(bytes: &mut [u8], offset: usize, n: usize) {
    bytes[offset..offset + 2].copy_from_slice(&(n as u16).to_le_bytes());
}

fn put32(bytes: &mut [u8], offset: usize, n: usize) {
    bytes[offset..offset + 4].copy_from_slice(&(n as u32).to_le_bytes());
}

fn listing(image: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = vec![];
    list(image, BASE as u64, &Cancel::default(), |e| entries.push(e))?;
    Ok(entries)
}

fn export(image: &Path, entry: &Entry, expected: &[u8]) -> io::Result<()> {
    assert!(entry.recoverable);
    let dst = image.with_extension(entry.id.to_string());
    let copy = || recover(image, BASE as u64, entry.id, &dst, &Cancel::default());
    assert_eq!(copy()?, format!("{:x}", Sha256::digest(expected)));
    assert_eq!(copy().unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(dst)?, expected);
    Ok(())
}

fn refuse(image: &Path, id: u64) {
    let dst = image.with_extension("refused");
    assert!(recover(image, BASE as u64, id, &dst, &Cancel::default()).is_err());
    assert!(!dst.exists());
}

fn short(name: &[u8; 11], attr: u8, cluster: usize, size: usize) -> [u8; 32] {
    let mut entry = [0; 32];
    entry[..11].copy_from_slice(name);
    entry[11] = attr;
    put16(&mut entry, 20, cluster >> 16);
    put16(&mut entry, 26, cluster);
    put32(&mut entry, 28, size);
    entry
}

fn vfat(text: &str, alias: &[u8; 11], ordinal: usize, deleted: bool) -> [u8; 32] {
    let mut record = [0; 32];
    let units: Vec<_> = text.encode_utf16().chain([0]).collect();
    record[0] = if deleted {
        0xe5
    } else {
        ordinal as u8 | if ordinal * 13 >= units.len() { 0x40 } else { 0 }
    };
    record[11] = 15;
    for &b in alias {
        record[13] = record[13].rotate_right(1).wrapping_add(b);
    }
    for (i, off) in [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30]
        .into_iter()
        .enumerate()
    {
        let code = units.get((ordinal - 1) * 13 + i).copied().unwrap_or(0xffff);
        put16(&mut record, off, code as usize);
    }
    record
}

fn write_link(fat: &mut [u8], bits: usize, cluster: usize, value: usize) {
    let p = cluster * bits / 8;
    match bits {
        12 if cluster % 2 == 1 => put16(fat, p, (fat[p] & 15) as usize | value << 4),
        12 => put16(fat, p, ((fat[p + 1] & 0xf0) as usize) << 8 | (value & 4095)),
        16 => put16(fat, p, value),
        _ => put32(fat, p, value),
    }
}

fn classic(bits: usize) -> (Vec<u8>, usize, usize) {
    // First FAT12 link straddles a 4 KiB cache page. FAT32 has a stale
    // inactive copy and uses both halves of the start-cluster field.
    let (count, first) = match bits {
        12 => (3000, 2389),
        16 => (8140, 4001),
        _ => (65540, 65537),
    };
    let fat = ((count + 2) * bits).div_ceil(UNIT * 8);
    let root = 1 + 2 * fat;
    let heap = root + usize::from(bits != 32);
    let at = |c: usize| BASE + UNIT * (heap + c - 2);
    let mut disk = vec![0; at(count + 2)];
    let b = &mut disk[BASE..];
    b[510..512].copy_from_slice(&[0x55, 0xaa]);
    put16(b, 11, UNIT);
    b[13] = 1;
    b[14] = 1;
    b[16] = 2;
    b[21] = 0xf8;
    put32(b, 32, heap + count);
    if bits == 32 {
        put32(b, 36, fat);
        b[40] = 0x81;
        put32(b, 44, 2);
    } else {
        b[17] = 16;
        put16(b, 22, fat);
    }
    for copy in usize::from(bits == 32)..2 {
        let table = &mut b[(1 + fat * copy) * UNIT..];
        for (c, v) in [
            (2, usize::MAX),
            (3, 12),
            (12, usize::MAX),
            (first, 7),
            (7, usize::MAX),
        ] {
            write_link(table, bits, c, v);
        }
    }
    b[root * UNIT..root * UNIT + 32].copy_from_slice(&short(b"FOLDER     ", 16, 3, 0));
    b[root * UNIT + 32..root * UNIT + 64].copy_from_slice(&short(b"\xe5LD        ", 16, 20, 0));
    // A stale child must inherit deletion from its freed parent.
    let old = &mut disk[at(20)..];
    old[..32].copy_from_slice(&short(b".          ", 16, 20, 0));
    old[32..64].copy_from_slice(&short(b"..         ", 16, 0, 0));
    old[64..96].copy_from_slice(&short(b"OLD     TXT", 32, 21, 3));
    disk[at(21)..at(21) + 3].copy_from_slice(b"old");
    let alias = b"LONGNA~1TXT";
    for i in 0..15 {
        let off = at(3) + 32 * i;
        disk[off..off + 32].copy_from_slice(&short(b"VOLUME     ", 8, 0, 0));
    }
    disk[at(4) - 32..at(4)].copy_from_slice(&vfat(LONG, alias, 2, false));
    let sub = &mut disk[at(12)..];
    sub[..32].copy_from_slice(&vfat(LONG, alias, 1, false));
    sub[32..64].copy_from_slice(&short(alias, 32, first, 600));
    sub[64..96].copy_from_slice(&vfat("Erased.txt", b"ERASED  TXT", 1, true));
    sub[96..128].copy_from_slice(&short(b"\xe5RASED  TXT", 32, 4, 600));
    sub[128..160].copy_from_slice(&short(b"EMPTY   BIN", 32, 0, 0));
    sub[160..192].copy_from_slice(&short(b"CYCLE      ", 16, 3, 0));
    disk[at(first)..at(first + 1)].fill(b'A');
    disk[at(7)..at(8)].fill(b'B');
    disk[at(4)..at(6)].fill(b'C');
    (disk, at(12), fat)
}

#[test]
fn all_fat_widths_follow_fragmented_directories_and_live_files() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    for bits in [12, 16, 32] {
        let (disk, at, _) = classic(bits);
        let image = tmp.path().join(format!("fat{bits}"));
        fs::write(&image, &disk)?;
        let items = listing(&image)?;
        assert_eq!(items.len(), 7);
        assert_eq!(items[1].path, format!("/FOLDER/{LONG}"));
        assert_eq!(items[1].id, at as u64 + 32);
        assert_eq!(items[2].path, "/FOLDER/Erased.txt");
        assert!(items[2].deleted && items[6].deleted);
        assert_eq!(items[6].path, "/_LD/OLD.TXT");
        export(
            &image,
            &items[1],
            &[vec![b'A'; UNIT], vec![b'B'; 88]].concat(),
        )?;
        export(&image, &items[2], &[b'C'; 600])?;
        export(&image, &items[3], b"")?;
        export(&image, &items[6], b"old")?;
        refuse(&image, items[0].id);
        refuse(&image, at as u64); // an LFN slot, not a file
        assert_eq!(fs::read(image)?, disk);
    }
    Ok(())
}

#[test]
fn fat_rejects_reallocated_tails_and_cycles_and_falls_back_to_alias() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let image = tmp.path().join("fat");
    let (mut disk, at, fat) = classic(12);
    disk[at + 13] ^= 1; // LFN checksum
    for copy in 0..2 {
        write_link(&mut disk[BASE + UNIT * (1 + copy * fat)..], 12, 7, 2389);
    }
    write_link(&mut disk[BASE + UNIT * (1 + fat)..], 12, 5, 0xfff);
    fs::write(&image, &disk)?;
    let entries = listing(&image)?;
    assert_eq!(entries[1].path, "/FOLDER/LONGNA~1.TXT");
    for file in &entries[1..3] {
        assert!(!file.recoverable);
        refuse(&image, file.id);
    }
    disk[BASE + 13] = 0;
    fs::write(&image, &disk)?;
    assert!(listing(&image).is_err());
    Ok(())
}

const EX_FAT: usize = BASE + 58 * UNIT;
fn heap(c: usize) -> usize {
    BASE + (100 + c - 2) * UNIT
}

fn ex_entry(
    name: &str,
    first: usize,
    length: usize,
    initialized: usize,
    flags: u8,
    deleted: bool,
) -> Vec<u8> {
    let chars: Vec<_> = name.encode_utf16().collect();
    let n = chars.len().div_ceil(15);
    let mut set = vec![0u8; (n + 2) * 32];
    set[0] = 0x85;
    set[1] = n as u8 + 1;
    set[4] = if name == "Child" { 0x10 } else { 0x20 };
    set[32] = 0xc0;
    set[33] = flags;
    set[35] = chars.len() as u8;
    put32(&mut set, 40, initialized);
    put32(&mut set, 52, first);
    put32(&mut set, 56, length);
    for (i, c) in chars.chunks(15).enumerate() {
        let offset = 64 + i * 32;
        set[offset] = 0xc1;
        for (j, ch) in c.iter().enumerate() {
            put16(&mut set, offset + 2 + 2 * j, *ch as usize);
        }
    }
    let mut sum = 0u16;
    for &b in set[..2].iter().chain(&set[4..]) {
        sum = sum.rotate_right(1).wrapping_add(u16::from(b));
    }
    put16(&mut set, 2, sum as usize);
    if deleted {
        for slot in set.chunks_mut(32) {
            slot[0] &= 0x7f;
        }
    }
    set
}

fn exfat() -> Vec<u8> {
    let count = 4104;
    let mut disk = vec![0; heap(count + 2)];
    let b = &mut disk[BASE..];
    b[3..11].copy_from_slice(b"EXFAT   ");
    put32(b, 72, 100 + count);
    put32(b, 80, 24);
    put32(b, 84, 34);
    put32(b, 88, 100);
    put32(b, 92, count);
    put32(b, 96, 2);
    b[106] = 1;
    b[108] = 9;
    b[110] = 2;
    b[510..512].copy_from_slice(&[0x55, 0xaa]);
    for (c, v) in [
        (2, 9),
        (9, usize::MAX),
        (3, 8),
        (8, usize::MAX),
        (4098, 12),
        (12, usize::MAX),
        (10, 10), // stale FAT data ignored on a NoFatChain stream
        (13, 17),
        (17, usize::MAX),
    ] {
        put32(&mut disk, EX_FAT + c * 4, v);
    }
    for c in [2, 3, 5, 8, 9, 10, 11, 12, 4098] {
        let index = c - 2;
        let bitmap = if index >= 4096 { heap(8) } else { heap(3) };
        disk[bitmap + index / 8 % UNIT] |= 1 << (index % 8);
    }
    let root = &mut disk[heap(2)..heap(3)];
    root[0] = 0x81; // stale inactive bitmap record
    root[32] = 0x81;
    root[33] = 1;
    put32(root, 52, 3);
    put32(root, 56, count / 8);
    for i in 2..15 {
        root[i * 32] = 0x83;
    }
    let dir = ex_entry("Child", 5, UNIT, UNIT, 3, false);
    root[UNIT - 32..].copy_from_slice(&dir[..32]);
    disk[heap(9)..heap(9) + 64].copy_from_slice(&dir[32..]);
    let mut offset = heap(5);
    for set in [
        ex_entry(LONG, 4098, 600, 525, 1, false),
        ex_entry("NoFatChain", 10, 600, 600, 3, false),
        ex_entry("Erased chain", 13, 600, 600, 1, true),
        ex_entry("Gone", 14, 600, 600, 3, true),
        ex_entry("Impossible", 16, 5, 6, 3, true),
    ] {
        disk[offset..offset + set.len()].copy_from_slice(&set);
        offset += set.len();
    }
    for (c, v) in [
        (4098, 1),
        (12, 2),
        (10, 3),
        (11, 4),
        (13, 5),
        (17, 6),
        (14, 7),
        (15, 8),
    ] {
        disk[heap(c)..heap(c + 1)].fill(v);
    }
    disk
}

#[test]
fn exfat_fragmented_bitmap_chains_contiguous_streams_and_zero_tail() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let image = tmp.path().join("exfat");
    let disk = exfat();
    fs::write(&image, &disk)?;
    let files = listing(&image)?;
    assert_eq!(files.len(), 6);
    assert_eq!(files[1].path, format!("/Child/{LONG}"));
    assert_eq!(files[1].id, heap(5) as u64);
    assert!(files[3].deleted && files[4].deleted);
    export(
        &image,
        &files[1],
        &[vec![1; 512], vec![2; 13], vec![0; 75]].concat(),
    )?;
    for (file, val) in files[2..5].iter().zip([3, 5, 7]) {
        export(&image, file, &[vec![val; 512], vec![val + 1; 88]].concat())?;
    }
    assert!(!files[5].recoverable);
    refuse(&image, files[5].id);
    assert_eq!(fs::read(image)?, disk);
    Ok(())
}

#[test]
fn exfat_rechecks_each_bitmap_bit_and_the_set_checksum() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let image = tmp.path().join("exfat");
    let mut disk = exfat();
    fs::write(&image, &disk)?;
    let original = listing(&image)?;
    disk[heap(8)] = 0; // cluster 4098 became free
    disk[heap(3) + 1] |= 0xa0; // freed streams' last clusters 15 and 17 reused
    disk[heap(5) + 128 + 2] ^= 1; // checksum
    fs::write(&image, &disk)?;
    let files = listing(&image)?;
    assert_eq!(files.len(), 5);
    assert!(files.iter().all(|file| !file.recoverable));
    for file in &original[1..] {
        refuse(&image, file.id);
    }
    Ok(())
}

#[test]
fn reject_bad_roots_missing_bitmaps_out_of_bounds_and_cancelled_access() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let image = tmp.path().join("exfat");
    let mut disk = exfat();
    let cancel = Cancel::default();
    fs::write(&image, &disk)?;
    assert!(list(&image, BASE as u64, &cancel, |_| cancel.cancel()).is_err());
    let output = image.with_extension("unused");
    assert!(recover(&image, BASE as u64, heap(5) as u64, &output, &cancel).is_err());
    assert!(!output.exists());
    assert!(list(&image, u64::MAX, &Cancel::default(), |_| {}).is_err());
    for (pos, bad) in [
        (EX_FAT + 9 * 4, 2),  // cyclic root
        (heap(2) + 32, 0x83), // missing active bitmap
        (heap(3), 0),         // root and bitmap marked free
        (BASE + 109, 255),    // impossible cluster shift
        (BASE + 79, 255),     // overflowing volume length
        (BASE + 88, 24),      // heap overlaps FAT
    ] {
        let saved = disk[pos];
        disk[pos] = bad;
        fs::write(&image, &disk)?;
        assert!(listing(&image).is_err(), "invalid byte at {pos}");
        disk[pos] = saved;
    }
    fs::write(&image, &disk)?;
    let changed = list(&image, BASE as u64, &Cancel::default(), |_| {
        fs::OpenOptions::new()
            .append(true)
            .open(&image)
            .unwrap()
            .write_all(&[1])
            .unwrap();
    });
    assert!(changed.unwrap_err().to_string().contains("source changed"));
    Ok(())
}

#[test]
fn free_cluster_runs_use_active_metadata_and_absolute_byte_offsets() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let image = tmp.path().join("disk");
    let ranges = || {
        let mut runs = vec![];
        free_ranges(&image, BASE as u64, &Cancel::default(), |start, len| {
            runs.push((start as usize, len as usize));
            Ok(())
        })?;
        Ok::<_, io::Error>(runs)
    };
    for bits in [12, 16, 32] {
        let (mut disk, sub, fat) = classic(bits);
        // Entry 5 disagrees. An inactive FAT32 table should have no influence.
        write_link(&mut disk[BASE + UNIT..], bits, 5, usize::MAX);
        fs::write(&image, &disk)?;
        let start = sub - 8 * UNIT; // cluster 4
        let runs = ranges()?;
        if bits == 32 {
            assert_eq!(runs[0], (start, 3 * UNIT));
        } else {
            assert_eq!(runs[0], (start, UNIT));
            assert_eq!(runs[1], (start + 2 * UNIT, UNIT));
        }
        assert!(runs.windows(2).all(|p| p[0].0 + p[0].1 < p[1].0));
        assert_eq!(runs.last().unwrap().0 + runs.last().unwrap().1, disk.len());
        assert!(runs[0].0 > BASE + 2 * fat * UNIT);
    }
    let disk = exfat();
    fs::write(&image, &disk)?;
    // Cluster 13 has a stale link. Its bit is free. Cluster 4098 is in the
    // second, non-adjacent bitmap cluster and must split a large free run.
    assert_eq!(
        ranges()?,
        [
            (heap(4), UNIT),
            (heap(6), 2 * UNIT),
            (heap(13), (4098 - 13) * UNIT),
            (heap(4099), 7 * UNIT),
        ]
    );
    let err = free_ranges(&image, BASE as u64, &Cancel::default(), |_, _| {
        Err(io::Error::other("stop"))
    });
    assert_eq!(err.unwrap_err().to_string(), "stop");
    let cancel = Cancel::default();
    assert!(
        free_ranges(&image, BASE as u64, &cancel, |_, _| {
            cancel.cancel();
            Ok(())
        })
        .is_err()
    );
    Ok(())
}
