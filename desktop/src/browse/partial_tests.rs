use super::*;
use crate::ntfs_image;
use std::fs;

pub(super) fn image() -> Vec<u8> {
    use ntfs_image::*;
    let mut disk = fixture(SECTOR);
    let mft = file(
        0,
        "$MFT",
        vec![
            data(SECTOR, PRIMARY, 19 * RECORD),
            resident(0xb0, &[0xff, 0xff, 0, 0, 0, 0, 0, 0]),
        ],
    );
    for table in [PRIMARY, MIRROR] {
        set(&mut disk, BASE + table * SECTOR, mft);
    }
    for (id, name, stream) in [
        (16, "notes.txt", data(SECTOR, 112, 2 * SECTOR + 123)),
        (17, "missing.bin", data(SECTOR, 115, SECTOR)),
        (18, "readme.txt", resident(0x80, b"complete")),
    ] {
        let mut record = file(id, name, vec![stream]);
        record[22] = 0;
        set(&mut disk, BASE + PRIMARY * SECTOR + id * RECORD, record);
    }
    // The middle cluster belongs to another file. The last is only partly used.
    disk[BASE + MAP * SECTOR + 112 / 8] &= !0b101;
    for (i, &byte) in b"AXB".iter().enumerate() {
        disk[BASE + (112 + i) * SECTOR..][..SECTOR].fill(byte);
    }
    disk[BASE..BASE + (CLUSTERS + 1) * SECTOR].to_vec()
}

fn query(backup: bool) -> Query {
    Query {
        partition: None,
        backup: backup.then(|| BackupRequest {
            offset: "0".into(),
            length: ((ntfs_image::CLUSTERS + 1) * ntfs_image::SECTOR).to_string(),
            sector: ntfs_image::SECTOR as u32,
        }),
        search: String::new(),
        deleted: true,
        recoverable: false,
        page: 0,
    }
}

#[test]
fn partial_export_requires_visible_id_and_explicit_mode() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("ntfs.img");
    fs::write(&src, image()).unwrap();
    let ws = Workspace::default();
    ws.lock().select_image(src);
    let cancel = Cancel::default();
    let page = ws.list_page(query(false), cancel.clone()).unwrap();
    assert_eq!(page.rows.len(), 3);
    let [some, none, full] = page.rows.as_slice() else {
        panic!()
    };
    assert!(some.mode == Some(SaveMode::PartialNtfs));
    assert_eq!(some.estimate.as_ref().unwrap().percent, 66);
    assert_eq!(some.estimate.as_ref().unwrap().lost_bytes, "512");
    assert!(none.mode.is_none());
    assert_eq!(none.estimate.as_ref().unwrap().percent, 0);
    assert!(full.mode == Some(SaveMode::Strict));
    assert_eq!(full.estimate.as_ref().unwrap().percent, 100);

    let reject = |id, mode| assert!(ws.export(id, mode, |_| panic!(), cancel.clone()).is_err());
    reject("16", SaveMode::default());
    for id in ["17", "18", "016", "+16", "16.0", "4294967312", "../16"] {
        reject(id, SaveMode::PartialNtfs);
    }
    let filtered = ws
        .list_page(
            Query {
                recoverable: true,
                ..query(false)
            },
            cancel.clone(),
        )
        .unwrap();
    assert_eq!(filtered.rows.len(), 1);
    assert_eq!(filtered.rows[0].id, "18");
    reject("16", SaveMode::PartialNtfs);
}

#[test]
fn primary_and_backup_exports_replace_only_reused_bytes() {
    for backup in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("ntfs.img");
        let dest = tmp.path().join("partial.bin");
        let mut d = image();
        if backup {
            d[..ntfs_image::SECTOR].fill(0);
        }
        fs::write(&src, &d).unwrap();
        let ws = Workspace::default();
        ws.lock().select_image(src.clone());
        ws.list_page(query(backup), Cancel::default()).unwrap();
        let save = |cancel| {
            ws.export(
                "16",
                SaveMode::PartialNtfs,
                |_| Ok(Some(dest.clone())),
                cancel,
            )
        };
        let stop = Cancel::default();
        stop.cancel();
        assert!(save(stop).is_err());
        assert!(!dest.exists());
        let saved = save(Cancel::default()).unwrap().unwrap();
        assert!(save(Cancel::default()).is_err());
        let p = saved.partial.unwrap();
        assert_eq!(p.id, "16");
        assert_eq!(p.percent, 66);
        assert_eq!(p.size, "1147");
        assert_eq!(p.lost_bytes, "512");
        assert_eq!(
            saved.sha256,
            "4f6c7129d65cca1767eb51a3bfd3ad6a79fd7ee8f007b289fd88058af7bbdd16"
        );
        let data = fs::read(dest).unwrap();
        assert_eq!(&data[..512], &[b'A'; 512]);
        assert_eq!(&data[512..1024], &[0; 512]);
        assert_eq!(&data[1024..], &[b'B'; 123]);
        assert_eq!(fs::read(src).unwrap(), d);
    }
}
