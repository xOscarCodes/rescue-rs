//! Portable MFT/MFTMirr image fixtures and an optional check with NTFS-3G.
use rescue::{
    Cancel,
    ntfs::{MftStatus, check_mft, repair_mft},
};
use std::{fs, io, process::Command};

const BASE: usize = 1024;
const SECTOR: usize = 512;
const RECORD: usize = 1024;
const CLUSTERS: usize = 128;
const PRIMARY: usize = 16;
const MIRROR: usize = 72;
const MAP: usize = 80;

fn set<const N: usize>(b: &mut [u8], pos: usize, bytes: [u8; N]) {
    b[pos..pos + N].copy_from_slice(&bytes);
}

fn resident(ty: u32, value: &[u8]) -> Vec<u8> {
    let mut a = vec![0; (24 + value.len()).next_multiple_of(8)];
    set(&mut a, 0, ty.to_le_bytes());
    set(&mut a, 16, (value.len() as u32).to_le_bytes());
    a[20] = 24;
    a[24..24 + value.len()].copy_from_slice(value);
    a
}

fn data(cluster: usize, start: usize, size: usize) -> Vec<u8> {
    let mut a = vec![0; 72];
    let length = size.div_ceil(cluster);
    a[0] = 0x80;
    a[8] = 1;
    set(&mut a, 24, (length as u64 - 1).to_le_bytes());
    a[32] = 64;
    set(&mut a, 40, ((length * cluster) as u64).to_le_bytes());
    set(&mut a, 48, (size as u64).to_le_bytes());
    set(&mut a, 56, (size as u64).to_le_bytes());
    set(&mut a, 64, [0x11, length as u8, start as u8, 0]);
    a
}

fn file(id: usize, name: &str, attrs: Vec<Vec<u8>>) -> [u8; RECORD] {
    let mut b = [0; RECORD];
    set(&mut b, 0, *b"FILE");
    b[4] = 48;
    b[6] = 3;
    b[16] = 1;
    b[18] = 1;
    b[20] = 56;
    b[22] = if id == 5 { 3 } else { 1 };
    set(&mut b, 28, (RECORD as u32).to_le_bytes());
    b[44] = id as u8;
    let mut filename = vec![0; 66];
    set(&mut filename, 0, ((1u64 << 48) | 5).to_le_bytes());
    filename[64] = name.len() as u8;
    filename[65] = 3;
    filename.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
    let common = [resident(0x10, &[0; 72]), resident(0x30, &filename)];
    let mut at = 56;
    for (i, mut a) in common.into_iter().chain(attrs).enumerate() {
        let n = a.len();
        set(&mut a, 4, (n as u32).to_le_bytes());
        a[14] = i as u8;
        b[at..at + n].copy_from_slice(&a);
        at += n;
    }
    set(&mut b, at, u32::MAX.to_le_bytes());
    set(&mut b, 24, (at as u32 + 8).to_le_bytes());
    for (i, at) in [510, 1022].into_iter().enumerate() {
        b.copy_within(at..at + 2, 50 + i * 2);
        set(&mut b, at, [0x34, 0x12]);
    }
    set(&mut b, 48, [0x34, 0x12]);
    b
}

fn fixture(cluster: usize) -> Vec<u8> {
    let at = |lcn| BASE + lcn * cluster;
    let mut b = vec![0; at(CLUSTERS) + SECTOR + 57];
    b[..BASE].fill(0x42);
    b[at(CLUSTERS) + SECTOR..].fill(0xba);
    let boot = &mut b[BASE..];
    set(boot, 0, *b"\xebR\x90NTFS    ");
    set(boot, 11, (SECTOR as u16).to_le_bytes());
    boot[13] = (cluster / SECTOR) as u8;
    boot[21] = 0xf8;
    boot[28] = (BASE / SECTOR) as u8;
    set(
        boot,
        40,
        ((CLUSTERS * cluster / SECTOR) as u64).to_le_bytes(),
    );
    boot[48] = PRIMARY as u8;
    boot[56] = MIRROR as u8;
    boot[64] = 246; // 2^10
    boot[68] = 244;
    set(boot, 510, [0x55, 0xaa]);
    b.copy_within(BASE..BASE + SECTOR, at(CLUSTERS));
    let span = cluster.max(4 * RECORD);
    let mut info = [0; 12];
    info[8] = 3;
    info[9] = 1;
    let records = [
        file(
            0,
            "$MFT",
            vec![
                data(cluster, PRIMARY, 16 * RECORD),
                resident(0xb0, &[0xff; 8]),
            ],
        ),
        file(1, "$MFTMirr", vec![data(cluster, MIRROR, span)]),
        file(2, "$LogFile", vec![data(cluster, 90, 8192)]),
        file(
            3,
            "$Volume",
            vec![resident(0x70, &info), resident(0x80, &[])],
        ),
        file(4, "$AttrDef", vec![]),
        file(5, ".", vec![]),
        file(6, "$Bitmap", vec![data(cluster, MAP, CLUSTERS / 8)]),
        file(7, "$Boot", vec![data(cluster, 0, 8192)]),
    ];
    for (id, record) in records.into_iter().enumerate() {
        set(&mut b, at(PRIMARY) + id * RECORD, record);
    }
    b.copy_within(at(PRIMARY)..at(PRIMARY) + span, at(MIRROR));
    b[at(MAP)..at(MAP) + CLUSTERS / 8].fill(0xff);
    b
}

#[test]
fn either_direction_restores_only_the_indicated_bytes() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let cancel = Cancel::default();
    for cluster in [512, 8192] {
        let pristine = fixture(cluster);
        let span = cluster.max(4 * RECORD);
        for (lcn, expected) in [
            (PRIMARY, MftStatus::RepairPrimary),
            (MIRROR, MftStatus::RepairMirror),
        ] {
            let dst = temp.path().join(format!("copy-{cluster}-{lcn}"));
            let pos = BASE + lcn * cluster;
            let mut damaged = pristine.clone();
            // Break every FILE in the prefix, including $Bitmap with a large cluster.
            for i in (pos..pos + span).step_by(RECORD) {
                damaged[i + 510] ^= 1;
            }
            fs::write(&src, &damaged)?;
            let report = check_mft(&src, BASE as u64, &cancel)?;
            assert_eq!(report.status, expected, "{report:?}");
            assert_eq!(report.primary_offset, (BASE + PRIMARY * cluster) as u64);
            assert_eq!(report.mirror_offset, (BASE + MIRROR * cluster) as u64);
            assert_eq!(report.record_size, RECORD as u64);
            assert_eq!(report.mirrored_bytes, span as u64);
            assert_eq!(
                report.differing_records,
                (0..(span / RECORD) as u64).collect::<Vec<_>>()
            );
            assert_eq!(report.primary_error.is_some(), lcn == PRIMARY);
            assert_eq!(report.mirror_error.is_some(), lcn == MIRROR);
            assert_eq!(
                repair_mft(&src, &dst, BASE as u64, &cancel)?.status,
                expected
            );
            assert_eq!(
                check_mft(&dst, BASE as u64, &cancel)?.status,
                MftStatus::Matching
            );
            assert!(fs::read(&src)? == damaged);
            assert!(fs::read(&dst)? == pristine);
        }
    }
    Ok(())
}

#[test]
fn refuses_stale_ambiguous_split_and_matching_copies() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let dst = temp.path().join("copy");
    let p = BASE + PRIMARY * SECTOR;
    let m = BASE + MIRROR * SECTOR;
    let map = BASE + MAP * SECTOR;
    let cancel = Cancel::default();
    for (changes, expected) in [
        (vec![], MftStatus::Matching),
        (vec![p + 8], MftStatus::Ambiguous), // competing log sequence
        (vec![p + 510, m + RECORD + 510], MftStatus::BothInvalid),
        (vec![p, m], MftStatus::BothInvalid), // equal and corrupt
        (vec![p + 510, p + 2 * RECORD + 8], MftStatus::Ambiguous),
        (vec![m + 510, map + MIRROR / 8], MftStatus::BothInvalid), // mirror marked free
        (vec![m + 510, p + 5 * RECORD + 22], MftStatus::BothInvalid), // root missing
    ] {
        let mut b = fixture(SECTOR);
        for i in changes {
            b[i] ^= 1;
        }
        fs::write(&src, &b)?;
        let report = check_mft(&src, BASE as u64, &cancel)?;
        assert_eq!(report.status, expected, "{report:?}");
        assert!(repair_mft(&src, &dst, BASE as u64, &cancel).is_err());
        assert!(!dst.exists());
        assert!(fs::read(&src)? == b);
    }
    Ok(())
}

#[test]
fn refuses_inconsistent_geometry_overlaps_cancellation_and_clobber() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let dst = temp.path().join("copy");
    let cancel = Cancel::default();
    let mut damaged = fixture(SECTOR);
    damaged[BASE + MIRROR * SECTOR..BASE + MIRROR * SECTOR + 4 * RECORD].fill(0);
    let backup = BASE + CLUSTERS * SECTOR;
    for i in [0, 28, 40, 56, 64, 68, 510] {
        let mut broken = damaged.clone();
        if i == 56 {
            broken[BASE + i] = (PRIMARY + 1) as u8;
            broken[backup + i] = (PRIMARY + 1) as u8;
        } else {
            broken[BASE + i] ^= 1;
        }
        fs::write(&src, broken)?;
        assert!(
            check_mft(&src, BASE as u64, &cancel).is_err(),
            "boot offset {i}"
        );
        assert!(repair_mft(&src, &dst, BASE as u64, &cancel).is_err());
        assert!(!dst.exists());
    }
    fs::write(&src, &damaged[..backup + 511])?;
    assert!(check_mft(&src, BASE as u64, &cancel).is_err());
    fs::write(&src, &damaged)?;
    assert_eq!(
        check_mft(&src, BASE as u64, &cancel)?.status,
        MftStatus::RepairMirror
    );
    assert!(check_mft(&src, u64::MAX, &cancel).is_err());
    assert!(repair_mft(&src, &src, BASE as u64, &cancel).is_err());
    fs::write(&dst, b"keep")?;
    assert_eq!(
        repair_mft(&src, &dst, BASE as u64, &cancel)
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(&dst)?, b"keep");
    cancel.cancel();
    assert!(check_mft(&src, BASE as u64, &cancel).is_err());
    assert!(repair_mft(&src, &temp.path().join("stopped"), BASE as u64, &cancel).is_err());
    assert_eq!(fs::read_dir(temp.path())?.count(), 2);
    assert!(fs::read(&src)? == damaged);
    Ok(())
}

#[test]
#[ignore = "requires mkntfs, ntfscp and ntfsls from NTFS-3G on PATH"]
fn native_ntfs_images() -> io::Result<()> {
    let cancel = Cancel::default();
    for (sector, cluster) in [
        ("512", "4096"),
        ("4096", "4096"),
        ("512", "8192"),
        ("512", "65536"),
    ] {
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("source");
        fs::File::create(&src)?.set_len(32 << 20)?;
        assert!(
            Command::new("mkntfs")
                .args(["-FQ", "-s", sector, "-c", cluster])
                .arg(&src)
                .output()?
                .status
                .success()
        );
        let marker = tmp.path().join("marker");
        fs::write(&marker, b"NTFS restoration test\n")?;
        assert!(
            Command::new("ntfscp")
                .arg(&src)
                .arg(&marker)
                .arg("/keep.txt")
                .output()?
                .status
                .success()
        );
        let original = fs::read(&src)?;
        let r = check_mft(&src, 0, &cancel)?;
        assert_eq!(r.status, MftStatus::Matching, "{r:?}");
        for offset in [r.primary_offset, r.mirror_offset] {
            let mut corrupt = original.clone();
            let pos = offset as usize;
            corrupt[pos..pos + r.mirrored_bytes as usize].fill(0);
            fs::write(&src, &corrupt)?;
            let dst = tmp.path().join(format!("restored-{offset}"));
            repair_mft(&src, &dst, 0, &cancel)?;
            assert!(fs::read(&src)? == corrupt);
            assert!(fs::read(&dst)? == original);
            let list = Command::new("ntfsls").arg(&dst).output()?;
            assert!(list.status.success());
            assert!(
                String::from_utf8_lossy(&list.stdout)
                    .lines()
                    .any(|name| name == "keep.txt")
            );
        }
    }
    Ok(())
}

#[test]
fn distinguishes_malformed_mapping_pairs_from_two_plausible_mirror_locations() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let dst = temp.path().join("copy");
    let cancel = Cancel::default();
    let pristine = fixture(SECTOR);
    let mut damaged = pristine.clone();
    let at = BASE + PRIMARY * SECTOR + RECORD;
    let mut mapping = data(SECTOR, MIRROR, 4 * RECORD);
    mapping[65] = 0; // zero-length run
    set(&mut damaged, at, file(1, "$MFTMirr", vec![mapping]));
    fs::write(&src, &damaged)?;
    let r = repair_mft(&src, &dst, BASE as u64, &cancel)?;
    assert_eq!(r.status, MftStatus::RepairPrimary);
    assert_eq!(r.differing_records, [1]);
    assert!(fs::read(&dst)? == pristine);

    // The first four sectors match the declared start, but the rest of the
    // stream has moved. Never patch eight contiguous sectors on this evidence.
    let mut replaced = data(SECTOR, MIRROR, 4 * RECORD);
    set(&mut replaced, 64, [0x11, 4, MIRROR as u8, 0x11, 4, 40, 0]);
    set(&mut damaged, at, file(1, "$MFTMirr", vec![replaced]));
    fs::write(&src, &damaged)?;
    let r = check_mft(&src, BASE as u64, &cancel)?;
    assert_eq!(r.status, MftStatus::Ambiguous);
    assert!(r.primary_error.is_some());
    assert!(r.mirror_error.is_none());
    let refused = temp.path().join("refused");
    assert!(repair_mft(&src, &refused, BASE as u64, &cancel).is_err());
    assert!(!refused.exists());

    let mirror = BASE + MIRROR * SECTOR;
    damaged[mirror..mirror + 4 * RECORD].fill(0);
    fs::write(&src, &damaged)?;
    assert_eq!(
        check_mft(&src, BASE as u64, &cancel)?.status,
        MftStatus::BothInvalid
    );
    assert!(repair_mft(&src, &refused, BASE as u64, &cancel).is_err());
    assert!(!refused.exists());
    Ok(())
}

#[test]
fn rejects_donor_whose_transaction_log_occupies_the_mirror() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("source");
    let dst = temp.path().join("copy");
    let cancel = Cancel::default();
    let mut b = fixture(SECTOR);
    let log = file(2, "$LogFile", vec![data(SECTOR, MIRROR, 4 * RECORD)]);
    set(&mut b, BASE + PRIMARY * SECTOR + 2 * RECORD, log);
    let mirror = BASE + MIRROR * SECTOR;
    b[mirror..mirror + 4 * RECORD].fill(0);
    fs::write(&src, &b)?;
    let report = check_mft(&src, BASE as u64, &cancel)?;
    assert_eq!(report.status, MftStatus::BothInvalid);
    assert!(repair_mft(&src, &dst, BASE as u64, &cancel).is_err());
    assert!(!dst.exists());
    assert!(fs::read(&src)? == b);
    Ok(())
}
