//! Generated FAT12 images. All operations use ordinary files and fresh folders.
use rescue::{
    Cancel,
    filesystem::{CopyOptions, CopyRecord, copy, verify_copy},
};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, fs, io, path::Path};

const BASE: usize = 1024;
const UNIT: usize = 512;
const ROOT: usize = BASE + 2 * UNIT;

fn offset(cluster: usize) -> usize {
    ROOT + (cluster - 1) * UNIT
}

fn put16(b: &mut [u8], i: usize, x: u16) {
    b[i..i + 2].copy_from_slice(&x.to_le_bytes());
}

fn slot(b: &mut [u8], at: usize, name: &[u8; 11], n: usize, data: Option<&[u8]>) {
    b[at..at + 11].copy_from_slice(name);
    b[at + 11] = if data.is_none() { 16 } else { 32 };
    put16(b, at + 26, n as u16);
    if let Some(data) = data {
        put16(b, at + 28, data.len() as u16);
        if !data.is_empty() {
            b[offset(n)..offset(n) + data.len()].copy_from_slice(data);
        }
    }
    if n != 0 && name[0] != 0xe5 {
        let index = BASE + UNIT + n * 3 / 2;
        if n % 2 == 1 {
            b[index] |= 0xf0;
            b[index + 1] = 0xff;
        } else {
            b[index] = 0xff;
            b[index + 1] |= 0x0f;
        }
    }
}

fn fixture() -> Vec<u8> {
    let mut b = vec![0; BASE + 128 * UNIT];
    let boot = &mut b[BASE..];
    put16(boot, 11, 512);
    boot[13] = 1;
    boot[14] = 1;
    boot[16] = 1;
    boot[17] = 16;
    boot[19] = 128;
    boot[21] = 0xf8;
    boot[22] = 1;
    boot[510..512].copy_from_slice(b"\x55\xaa");
    slot(&mut b, ROOT, b"DOCS       ", 2, None);
    slot(&mut b, ROOT + 32, b"DOCS2      ", 3, None);
    slot(&mut b, offset(2), b"NOTE    TXT", 4, Some(b"note"));
    slot(&mut b, offset(2) + 32, b"SUB        ", 5, None);
    slot(&mut b, offset(5), b"\xe5LD     TXT", 6, Some(b"old"));
    slot(&mut b, offset(5) + 32, b"EMPTY   BIN", 0, Some(b""));
    slot(&mut b, offset(2) + 64, b"\xe5USED   BIN", 7, Some(b"stale"));
    slot(&mut b, offset(3), b"REUSED  BIN", 7, Some(b"valid"));
    b
}

fn read_records(dir: &Path) -> Vec<serde_json::Value> {
    fs::read_to_string(dir.join("manifest.jsonl"))
        .unwrap()
        .lines()
        .map(|v| serde_json::from_str(v).unwrap())
        .collect()
}

#[test]
fn recursive_selection_preserves_nested_files_and_records_digests() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk.img");
    let dst = dir.path().join("copies");
    let image = fixture();
    fs::write(&src, &image)?;
    let opts = CopyOptions {
        path: "/DOCS/".into(),
        ..Default::default()
    };
    let mut records = Vec::new();
    let summary = copy(&src, BASE as u64, &dst, &opts, &Cancel::default(), |e| {
        records.push(e)
    })?;
    assert_eq!(
        (
            summary.files,
            summary.bytes,
            summary.skipped,
            summary.limited
        ),
        (3, 7, 1, false)
    );
    assert_eq!(fs::read(dst.join("files/DOCS/NOTE.TXT"))?, b"note");
    assert_eq!(fs::read(dst.join("files/DOCS/SUB/_LD.TXT"))?, b"old");
    assert_eq!(fs::read(dst.join("files/DOCS/SUB/EMPTY.BIN"))?, b"");
    assert!(!dst.join("files/DOCS2").exists());
    let manifest = read_records(&dst);
    assert_eq!(manifest.len(), 3);
    for (item, record) in manifest.iter().zip(&records) {
        assert_eq!(item, &serde_json::to_value(record)?);
        let data = fs::read(dst.join(&record.output))?;
        assert_eq!(record.entry.size, data.len() as u64);
        assert_eq!(record.sha256, format!("{:x}", Sha256::digest(&data)));
    }
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(dst.join("summary.json"))?)?,
        serde_json::to_value(summary)?
    );
    assert_eq!(fs::read(&src)?, image);
    assert_eq!(
        copy(&src, BASE as u64, &dst, &opts, &Cancel::default(), |_| {})
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(read_records(&dst), manifest);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&dst)?.permissions().mode() & 0o077, 0);
    }
    Ok(())
}

#[test]
fn deleted_filter_and_whole_file_quotas() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk.img");
    fs::write(&src, fixture())?;
    for (i, (deleted_only, max_files, max_bytes, expected)) in [
        (true, 7, 99, (1, 3, 1, false)),
        (false, 1, 7, (1, 4, 4, true)),
        (false, 9, 3, (2, 3, 3, true)),
        (false, 9, 0, (1, 0, 4, true)),
        (false, 0, 999, (0, 0, 5, true)),
        (false, 4, 12, (4, 12, 1, false)),
    ]
    .into_iter()
    .enumerate()
    {
        let opts = CopyOptions {
            deleted_only,
            max_files,
            max_bytes,
            ..Default::default()
        };
        let dst = dir.path().join(i.to_string());
        let mut records = Vec::new();
        let summary = copy(&src, BASE as u64, &dst, &opts, &Cancel::default(), |e| {
            records.push(e)
        })?;
        assert_eq!(
            (
                summary.files,
                summary.bytes,
                summary.skipped,
                summary.limited
            ),
            expected
        );
        assert_eq!(records.len() as u64, summary.files);
        assert_eq!(read_records(&dst).len(), records.len());
        assert!(verify_copy(&dst, &Cancel::default())?.ok());
        assert!(records.iter().all(|r| !deleted_only || r.entry.deleted));
    }
    Ok(())
}

#[test]
fn hostile_and_colliding_names_cannot_escape_or_overwrite() -> io::Result<()> {
    let mut b = fixture();
    for (i, raw) in [
        b"CON     TXT",
        b"PRN     TXT",
        b"LPT1       ",
        b"ABC:STR TXT",
        b"NOTE    TXT",
        b"note    txt",
        b"DOCS       ",
        b"bad?   .TXT",
        b"Name.      ",
        b"NUL     BIN",
    ]
    .iter()
    .enumerate()
    {
        slot(&mut b, ROOT + 32 * (i + 2), raw, 10 + i, Some(&[i as u8]));
    }
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk.img");
    let dst = dir.path().join("copies");
    fs::write(&src, b)?;
    let mut records = Vec::<CopyRecord>::new();
    let summary = copy(
        &src,
        BASE as u64,
        &dst,
        &CopyOptions::default(),
        &Cancel::default(),
        |e| records.push(e),
    )?;
    assert_eq!(summary.files, 14);
    assert!(verify_copy(&dst, &Cancel::default())?.ok());
    let mut seen = HashSet::new();
    for record in records {
        assert!(record.output.starts_with("files/"));
        assert!(seen.insert(record.output.to_ascii_lowercase()));
        for part in record.output.split('/') {
            assert!(!part.is_empty());
            assert!(!part.ends_with(['.', ' ']));
            assert!(!part.contains([':', '?', '\\']));
            assert!(!matches!(
                part.split('.')
                    .next()
                    .unwrap()
                    .to_ascii_uppercase()
                    .as_str(),
                "NUL" | "CON" | "PRN" | "LPT1"
            ));
        }
        assert_eq!(
            format!("{:x}", Sha256::digest(fs::read(dst.join(record.output))?)),
            record.sha256
        );
    }
    Ok(())
}

#[test]
fn refuses_bad_selections_and_cancels_between_complete_entries() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk.img");
    let dst = dir.path().join("copies");
    fs::write(&src, fixture())?;
    for selection in [
        "", "relative", "C:/DOCS", "/../x", "/./x", "/a//b", "/a\\b", "/missing",
    ] {
        let opts = CopyOptions {
            path: selection.into(),
            ..Default::default()
        };
        assert!(copy(&src, BASE as u64, &dst, &opts, &Cancel::default(), |_| {}).is_err());
        assert!(!dst.exists());
    }
    let cancel = Cancel::default();
    let result = copy(
        &src,
        BASE as u64,
        &dst,
        &CopyOptions::default(),
        &cancel,
        |_| cancel.cancel(),
    );
    assert!(result.is_err());
    assert_eq!(read_records(&dst).len(), 1);
    assert!(!dst.join("summary.json").exists());
    assert!(!verify_copy(&dst, &Cancel::default())?.ok());
    let dst = dir.path().join("cancelled");
    assert!(
        copy(
            &src,
            BASE as u64,
            &dst,
            &CopyOptions::default(),
            &cancel,
            |_| {}
        )
        .is_err()
    );
    assert!(!dst.exists());
    Ok(())
}

#[test]
fn replacing_source_path_does_not_redirect_later_copies() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk.img");
    let renamed = dir.path().join("renamed.img");
    let dst = dir.path().join("copies");
    let b = fixture();
    fs::write(&src, &b)?;
    let mut n = 0;
    let summary = copy(
        &src,
        BASE as u64,
        &dst,
        &CopyOptions::default(),
        &Cancel::default(),
        |_| {
            n += 1;
            if n == 1 {
                fs::rename(&src, &renamed).unwrap();
                fs::write(&src, [0u8; 512]).unwrap();
            }
        },
    )?;
    assert_eq!(summary.files, 4);
    assert_eq!(fs::read(dst.join("files/DOCS2/REUSED.BIN"))?, b"valid");
    assert_eq!(fs::read(renamed)?, b);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_replaced_directory_symlink_cannot_redirect_later_writes() -> io::Result<()> {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("image");
    let dest = dir.path().join("output");
    let outside = dir.path().join("outside");
    fs::create_dir(&outside)?;
    fs::write(&src, fixture())?;
    let result = copy(
        &src,
        BASE as u64,
        &dest,
        &CopyOptions::default(),
        &Cancel::default(),
        |_| {
            let docs = dest.join("files/DOCS");
            fs::rename(&docs, dest.join("previous")).unwrap();
            symlink(&outside, &docs).unwrap();
        },
    );
    assert!(result.is_err());
    assert_eq!(fs::read_dir(outside)?.count(), 0);
    assert!(!dest.join("summary.json").exists());
    assert_eq!(read_records(&dest).len(), 1);
    Ok(())
}

#[test]
fn an_output_name_created_between_entries_is_never_replaced() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("image");
    let dest = dir.path().join("output");
    fs::write(&src, fixture())?;
    let occupied = dest.join("files/DOCS/SUB/EMPTY.BIN");
    let result = copy(
        &src,
        BASE as u64,
        &dest,
        &CopyOptions::default(),
        &Cancel::default(),
        |record| {
            if record.entry.deleted {
                fs::write(&occupied, b"keep").unwrap();
            }
        },
    );
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(occupied)?, b"keep");
    assert_eq!(read_records(&dest).len(), 2);
    assert!(!dest.join("summary.json").exists());
    Ok(())
}

#[test]
fn source_changes_are_detected_before_another_export() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("image");
    let dest = dir.path().join("output");
    fs::write(&src, fixture())?;
    let result = copy(
        &src,
        BASE as u64,
        &dest,
        &CopyOptions::default(),
        &Cancel::default(),
        |_| {
            fs::write(&src, b"shortened").unwrap();
        },
    );
    assert!(result.is_err());
    assert_eq!(read_records(&dest).len(), 1);
    assert!(!dest.join("summary.json").exists());
    Ok(())
}

#[test]
fn exact_file_selection_from_ewf_uses_logical_bytes() -> io::Result<()> {
    use ewf_image::{EwfWriter, WriteCompression, WriteFormat, WriteOptions};

    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk.E01");
    let dst = dir.path().join("copies");
    let mut writer = EwfWriter::create(
        &src,
        WriteOptions {
            format: WriteFormat::Ewf1Physical,
            compression: WriteCompression::Zlib,
            ..WriteOptions::default()
        },
    )
    .map_err(io::Error::other)?;
    writer.write_all(&fixture()).map_err(io::Error::other)?;
    writer.finish().map_err(io::Error::other)?;
    let original = fs::read(&src)?;
    let opts = CopyOptions {
        path: "/DOCS/NOTE.TXT".into(),
        ..Default::default()
    };
    let summary = copy(&src, BASE as u64, &dst, &opts, &Cancel::default(), |_| {})?;
    assert_eq!((summary.files, summary.bytes, summary.skipped), (1, 4, 0));
    assert_eq!(fs::read(dst.join("files/DOCS/NOTE.TXT"))?, b"note");
    assert_eq!(original, fs::read(src)?);
    Ok(())
}

fn save_tree() -> io::Result<(tempfile::TempDir, std::path::PathBuf)> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk.img");
    let dest = dir.path().join("output");
    fs::write(&src, fixture())?;
    copy(
        &src,
        BASE as u64,
        &dest,
        &CopyOptions::default(),
        &Cancel::default(),
        |_| {},
    )?;
    Ok((dir, dest))
}

#[test]
fn verifier_detects_missing_changed_and_unlisted_contents_without_writes() -> io::Result<()> {
    let (dir, dest) = save_tree()?;
    let token = Cancel::default();
    let before = fs::read(dest.join("manifest.jsonl"))?;
    let summary = fs::read(dest.join("summary.json"))?;
    let report = verify_copy(&dest, &token)?;
    assert!(report.ok());
    assert_eq!(report.checked, 4);
    let note = dest.join("files/DOCS/NOTE.TXT");
    fs::write(&note, b"aaaa")?;
    fs::rename(
        dest.join("files/DOCS/SUB/_LD.TXT"),
        dir.path().join("moved"),
    )?;
    fs::write(dest.join("files/DOCS/SUB/spare.bin"), b"extra")?;
    fs::create_dir(dest.join("empty"))?;
    let report = verify_copy(&dest, &token)?;
    assert_eq!((report.checked, report.failed, report.extra), (4, 2, 2));
    assert!(!report.ok());
    assert_eq!(report.examples.len(), 2);
    assert_eq!(fs::read(note)?, b"aaaa");
    assert_eq!(before, fs::read(dest.join("manifest.jsonl"))?);
    assert_eq!(summary, fs::read(dest.join("summary.json"))?);
    token.cancel();
    assert!(verify_copy(&dest, &token).is_err());
    Ok(())
}

#[test]
fn rejects_forged_paths_duplicates_mixed_schemas_and_truncated_records() -> io::Result<()> {
    let (_dir, dest) = save_tree()?;
    let path = dest.join("manifest.jsonl");
    let records = read_records(&dest);
    let bad = |bytes: &[u8]| -> io::Result<()> {
        fs::write(&path, bytes)?;
        assert!(verify_copy(&dest, &Cancel::default()).is_err());
        Ok(())
    };
    for name in [
        "../elsewhere",
        "files/a/../../x",
        "/tmp/external",
        "C:\\external",
        "files/DOCS2/REUSED.BIN",
        "files/DOCS/NOTE.TXT:Zone.Identifier",
    ] {
        let mut first = records[0].clone();
        first["output"] = name.into();
        bad(format!("{first}\n").as_bytes())?;
    }
    for (field, value) in [
        ("path", serde_json::json!("/../try")),
        ("recoverable", false.into()),
        ("directory", true.into()),
        ("unrecognized", true.into()),
    ] {
        let mut first = records[0].clone();
        first["entry"][field] = value;
        bad(format!("{first}\n").as_bytes())?;
    }
    let mut first = records[0].clone();
    let e = &records[0]["entry"];
    first["entry"] = serde_json::json!([
        e["filesystem"],
        e["id"],
        e["path"],
        e["size"],
        false,
        e["deleted"],
        true
    ]);
    bad(format!("{first}\n").as_bytes())?;
    let mut first = records[0].clone();
    first["offset"] = 0.into();
    bad(format!("{first}\n").as_bytes())?;
    bad(format!("{0}\n{0}\n", records[0]).as_bytes())?;
    bad(records[0].to_string().as_bytes())?;
    bad(&vec![b' '; 200_000])?;
    Ok(())
}

#[test]
fn summary_is_required_and_must_describe_the_copy() -> io::Result<()> {
    let (dir, dest) = save_tree()?;
    let path = dest.join("summary.json");
    let token = Cancel::default();
    fs::rename(&path, dir.path().join("saved"))?;
    assert!(!verify_copy(&dest, &token)?.completed);
    fs::write(&path, b"[4,12,1,false]")?;
    assert!(verify_copy(&dest, &token).is_err());
    fs::write(
        &path,
        br#"{"files":4,"bytes":13,"skipped":1,"limited":false}"#,
    )?;
    assert!(!verify_copy(&dest, &token)?.completed);
    fs::write(
        &path,
        br#"{"files":4,"bytes":12,"skipped":1,"limited":false,"total":5}"#,
    )?;
    assert!(verify_copy(&dest, &token).is_err());
    Ok(())
}

#[cfg(unix)]
#[test]
fn refuses_symlinked_manifests_and_does_not_follow_links_in_the_tree() -> io::Result<()> {
    use std::os::unix::fs::symlink;
    let (dir, dest) = save_tree()?;
    let token = Cancel::default();
    let alias = dir.path().join("alias");
    symlink(&dest, &alias)?;
    assert!(verify_copy(&alias.join(""), &token).is_err());
    let outside = dir.path().join("outside");
    let sub = dest.join("files/DOCS/SUB");
    fs::rename(&sub, &outside)?;
    symlink(&outside, &sub)?;
    let note = dest.join("files/DOCS/NOTE.TXT");
    let moved = dir.path().join("note");
    fs::rename(&note, &moved)?;
    symlink(&moved, &note)?;
    let report = verify_copy(&dest, &token)?;
    assert_eq!(report.failed, 3);
    let manifest = dest.join("manifest.jsonl");
    let backup = dir.path().join("manifest");
    fs::rename(&manifest, &backup)?;
    symlink(&backup, &manifest)?;
    assert!(verify_copy(&dest, &token).is_err());
    Ok(())
}

#[cfg(unix)]
#[test]
fn hard_linked_files_cannot_supply_hashes_or_manifests() -> io::Result<()> {
    let (dir, dest) = save_tree()?;
    let token = Cancel::default();
    fs::hard_link(dest.join("files/DOCS/NOTE.TXT"), dir.path().join("same"))?;
    assert_eq!(verify_copy(&dest, &token)?.failed, 1);
    fs::hard_link(dest.join("manifest.jsonl"), dir.path().join("outside"))?;
    assert!(verify_copy(&dest, &token).is_err());
    Ok(())
}

#[test]
fn testdisk_advanced_stays_inside_the_original_slot_and_preserves_the_source() -> io::Result<()> {
    use rescue::testdisk_cmd::{Event, Report, parse};
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let source = root.join("testdisk.img");
    let mut bytes = fixture();
    bytes[510..512].copy_from_slice(&[85, 170]);
    let p = 446 + 16;
    bytes[p + 4] = 1;
    bytes[p + 8..p + 12].copy_from_slice(&(BASE as u32 / 512).to_le_bytes());
    bytes[p + 12..p + 16].copy_from_slice(&128u32.to_le_bytes());
    fs::write(&source, &bytes)?;
    let cancel = Cancel::default();
    let list = parse("partition_i386,advanced,2,list")?;
    let mut names = vec![];
    let reported = list.execute(&source, None, 50, 1024, &cancel, |ev| {
        if let Event::Listed(e) = ev {
            names.push(e.path);
        }
        Ok(())
    })?;
    assert!(matches!(reported, Report::Listed { entries: 2 }));
    assert_eq!(names, ["/DOCS", "/DOCS2"]);
    let copies = root.join("saved");
    let export = parse("partition_i386,advanced,2,list,recursive,fullpathname,filecopy")?;
    assert!(!list.needs_output() && export.needs_output());
    assert!(
        list.execute(&source, Some(&copies), 50, 1024, &cancel, |_| Ok(()))
            .is_err()
    );
    assert!(
        export
            .execute(&source, None, 50, 1024, &cancel, |_| Ok(()))
            .is_err()
    );
    assert!(!copies.exists());
    let report = export.execute(&source, Some(&copies), 50, 1024, &cancel, |_| Ok(()))?;
    assert!(matches!(report,Report::Copied(s) if s.files==4 && s.skipped==1));
    assert_eq!(fs::read(copies.join("files/DOCS/NOTE.TXT"))?, b"note");
    let deleted = root.join("deleted");
    let recover = parse("partition_i386,advanced,2,undelete,allundelete")?;
    let result = recover.execute(&source, Some(&deleted), 50, 1024, &cancel, |_| Ok(()))?;
    assert!(matches!(result,Report::Copied(s) if s.files==1 && s.skipped==1));
    assert_eq!(read_records(&deleted)[0]["entry"]["deleted"], true);
    assert_eq!(fs::read(&source)?, bytes);
    // The boot sector still claims 128 sectors. Constraining it to a
    // one-sector slot must not expose neighboring partition contents.
    bytes[p + 12..p + 16].copy_from_slice(&1u32.to_le_bytes());
    fs::write(&source, &bytes)?;
    let refused = root.join("refused");
    assert!(
        export
            .execute(&source, Some(&refused), 50, 1024, &cancel, |_| Ok(()))
            .is_err()
    );
    assert!(!refused.exists());
    Ok(())
}
