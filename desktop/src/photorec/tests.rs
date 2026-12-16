use super::*;
use rescue::Integrity;
use std::fs;

#[allow(dead_code)]
#[path = "../../../tests/common/ext_cmd.rs"]
mod ext_cmd;

fn request(selection: Selection) -> Request {
    Request {
        selection,
        sector: 512,
        partition: None,
        limit_mib: 1,
        max_files: 10,
        total_mib: Some(2),
    }
}

fn script(command: &str) -> Request {
    request(Selection::Script {
        command: command.into(),
        compat: false,
    })
}

fn fixture(data: &[u8]) -> (tempfile::TempDir, Workspace) {
    let root = tempfile::tempdir().unwrap();
    let image = root.path().join("selected.img");
    fs::write(&image, data).unwrap();
    let ws = Workspace::default();
    ws.lock().select_image(image);
    (root, ws)
}

#[test]
fn saved_ranges_are_read_only_and_preview_preserves_previous_report() {
    let mut data = vec![0; 4096];
    for at in [0, 512, 2048, 3072] {
        data[at..at + 198].copy_from_slice(&ext_cmd::bmp());
    }
    let (root, ws) = fixture(&data);
    let cancel = Cancel::default();
    let req = request(Selection::Session { compat: false });
    assert!(req.run(&ws, None, &cancel, &mut |_| {}).is_err());
    let session = root.path().join("selected.ses");
    let saved = b"#123\nmissing disk.img partition_none,255,blocksize,512,fileopt,everything,disable,bmp,enable,options,paranoid,keep_corrupted_file_no,wholespace,search,status=ext2_off,1,inter\n0-2\n6-6\n";
    fs::write(&session, saved).unwrap();
    ws.lock().photorec_session = Some(session.clone());
    ws.lock().report.stats.files = 45;
    let mut offsets = vec![];
    let stats = req
        .run(&ws, None, &cancel, &mut |event| {
            if let Event::Found(f) = event {
                assert!(f.filename.is_none());
                offsets.push(f.offset);
            }
        })
        .unwrap();
    assert_eq!(offsets, [512, 3072]);
    assert_eq!(stats.skipped_unselected, 5 * 512);
    assert_eq!(ws.lock().report.stats.files, 45);
    assert!(req.recover(&ws, &cancel).is_err());
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);

    ws.lock().parent = Some(root.path().into());
    let report = req.recover(&ws, &cancel).unwrap();
    assert_eq!(report.error, None);
    assert_eq!(
        (report.stats.files, report.stats.bytes),
        (stats.files, stats.bytes)
    );
    assert!(rescue::verify(&report.output.unwrap()).unwrap().ok());
    assert_eq!(fs::read(session).unwrap(), saved);
    assert_eq!(fs::read(root.path().join("selected.img")).unwrap(), data);
    ws.lock().select_image(root.path().join("new.img"));
    assert!(ws.lock().photorec_session.is_none());
}

#[test]
fn script_uses_only_selected_families_and_honors_sector_size() {
    let mut data = vec![0; 4096];
    let gif =
        b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";
    data[2048..2048 + gif.len()].copy_from_slice(gif);
    for at in [512, 1024] {
        data[at..at + 198].copy_from_slice(&ext_cmd::bmp());
    }
    let (root, ws) = fixture(&data);
    ws.lock().parent = Some(root.path().into());
    let mut req =
        script("partition_none,blocksize,512,fileopt,everything,disable,bmp,enable,search,1");
    req.sector = 1024;
    let result = req.recover(&ws, &Cancel::default()).unwrap();
    assert_eq!(result.error, None);
    assert_eq!(result.stats.range_offset, 1024);
    assert_eq!(result.stats.files, 1);
    assert_eq!(result.recent[0].offset, 1024);
    let output = result.output.unwrap();
    assert_eq!(
        fs::read(output.join(result.recent[0].filename.as_ref().unwrap())).unwrap(),
        ext_cmd::bmp()
    );
    assert!(rescue::verify(&output).unwrap().ok());
    assert_eq!(fs::read(root.path().join("selected.img")).unwrap(), data);
}

#[test]
fn no_fallback_on_conflicts_malformed_commands_or_cancellation() {
    let (root, ws) = fixture(&[0; 4096]);
    ws.lock().parent = Some(root.path().into());
    let cancel = Cancel::default();
    for req in [
        script("/tmp/other.img,search"),
        script("partition_none,fileopt,everything,disable,search"),
        script("partition_none,fileopt,jpg,enable,search,status=unformat"),
        script("partition_i386,1,search"),
        Request {
            partition: Some(0),
            ..script("search")
        },
        Request {
            sector: 1,
            ..script("search")
        },
        Request {
            total_mib: Some(0),
            ..script("search")
        },
        Request {
            max_files: 0,
            ..script("search")
        },
        Request {
            limit_mib: 0,
            ..script("search")
        },
    ] {
        let result = req.recover(&ws, &cancel).unwrap();
        assert!(result.error.is_some());
        assert!(result.output.is_none());
    }
    cancel.cancel();
    let stopped = script("partition_none,search")
        .recover(&ws, &cancel)
        .unwrap();
    assert!(stopped.stats.cancelled);
    assert!(stopped.output.is_none());
    assert!(
        script("partition_none,search")
            .run(&ws, None, &cancel, &mut |_| {})
            .is_err()
    );
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

// Two orphan directories in a standalone volume with an erased boot record.
fn fat() -> Vec<u8> {
    let mut data = vec![0; 128 * 512];
    for (sector, cluster) in [(10, 3), (16, 6)] {
        let dir = &mut data[sector * 512..];
        dir[..11].copy_from_slice(b".          ");
        dir[11] = 16;
        dir[26] = cluster;
        dir[32..43].copy_from_slice(b"..         ");
        dir[43] = 16;
        dir[64..75].copy_from_slice(b"LOST    BIN");
        dir[75] = 32;
        dir[90] = cluster + 6;
        dir[92] = 5;
    }
    data[22 * 512..22 * 512 + 5].copy_from_slice(b"first");
    data[28 * 512..28 * 512 + 5].copy_from_slice(b"other");
    data
}

#[test]
fn fat_batch_honors_partition_map_and_limits_before_publishing() {
    for embedded in [false, true] {
        let mut data = vec![];
        if embedded {
            data.resize(512, 0);
            data[510..].copy_from_slice(&[0x55, 0xaa]);
            data[450] = 1;
            data[454] = 1;
            data[458] = 128;
        }
        data.extend(fat());
        let (root, ws) = fixture(&data);
        ws.lock().parent = Some(root.path().into());
        let cancel = Cancel::default();
        let mut req = request(Selection::Fat { require_map: true });
        if embedded {
            ws.inspect(512, false, cancel.clone()).unwrap();
            req.partition = Some(0);
        }
        let failed = req.recover(&ws, &cancel).unwrap();
        assert!(failed.error.unwrap().contains("requires a current FAT"));
        assert!(failed.output.is_none());
        req.selection = Selection::Fat { require_map: false };
        req.max_files = 1;
        let failed = req.recover(&ws, &cancel).unwrap();
        assert!(failed.error.unwrap().contains("max_files"));
        assert!(failed.output.is_none());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);

        req.max_files = 2;
        let result = req.recover(&ws, &cancel).unwrap();
        assert_eq!(result.error, None);
        assert_eq!(result.stats.files, 2);
        let output = result.output.unwrap();
        assert!(rescue::verify(&output).unwrap().ok());
        for (f, bytes) in result.recent.iter().zip([b"other", b"first"]) {
            assert_eq!(f.integrity, Integrity::Estimated);
            assert_eq!(
                fs::read(output.join(f.filename.as_ref().unwrap())).unwrap(),
                bytes
            );
        }
        assert_eq!(fs::read(root.path().join("selected.img")).unwrap(), data);
    }
}

#[test]
fn script_review_reflects_the_native_parser_without_opening_an_image() {
    let text = script_summary(
        "partition_gpt,3,fileopt,everything,disable,bmp,enable,freespace,search",
        false,
    )
    .unwrap();
    assert_eq!(text, "GPT · Slot 3 · Free space only · Types · bmp");
    assert!(script_summary("partition_none,fileopt,mov/mdat,enable,search", true).is_ok());
    assert!(script_summary("partition_none,search,status=unformat", true).is_err());
    assert!(script_summary("fileopt,../image,enable,search", false).is_err());
    assert!(
        script_summary("partition_none,search", false)
            .unwrap()
            .starts_with("Whole image")
    );
}
