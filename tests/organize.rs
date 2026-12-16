use rescue::{Cancel, Options, organize, run, verify};
use std::{fs, io};

fn sample() -> io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let bytes=b"%PDF-1.4\n9 0 obj\n<</Title (../../Field: Notes)/ModDate (D:20220101120000Z)>>endobj\ntrailer<</Info 9 0 R>>\n%%EOF";
    fs::write(root.join("image"), bytes)?;
    fs::write(root.join("types.sig"), "project 0 \"%PDF-\"\n")?;
    let options = Options {
        formats: vec!["project".into()],
        signature_file: Some(root.join("types.sig")),
        ..Options::default()
    };
    run(
        &root.join("image"),
        Some(&root.join("raw")),
        &options,
        &Cancel::default(),
        |_| {},
    )?;
    Ok(dir)
}

#[test]
fn derived_name_clock_and_export_leave_original_intact() -> io::Result<()> {
    let temp = sample()?;
    let root = temp.path();
    let cancel = Cancel::default();
    let src = root.join("raw");
    let dst = root.join("named");
    let r = organize(&src, &dst, true, &cancel, |entry, m, time| {
        assert_eq!(m.suggested_name.as_deref(), Some("Field_Notes"));
        assert_eq!(m.unix_seconds, Some(1641038400));
        assert!(
            entry
                .filename
                .as_ref()
                .unwrap()
                .starts_with("20220101120000_Field_Notes__f")
        );
        assert!(time);
        Ok(())
    })?;
    assert_eq!((r.files, r.renamed, r.times_set), (1, 1, 1));
    let row: serde_json::Value = serde_json::from_slice(&fs::read(dst.join("manifest.jsonl"))?)?;
    let recovered = dst.join(row["filename"].as_str().unwrap());
    assert_eq!(fs::read(root.join("image"))?, fs::read(&recovered)?);
    let instant = recovered
        .metadata()?
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    assert_eq!(instant.as_secs(), 1641038400);
    assert!(verify(&src)?.ok() && verify(&dst)?.ok());
    assert_eq!(rescue::dfxml(&dst, &root.join("report.xml"), &cancel)?, 1);
    assert!(organize(&src, &dst, true, &cancel, |_, _, _| Ok(())).is_err());
    let mut row = row;
    row["filename"] = format!("../{}", row["filename"].as_str().unwrap()).into();
    fs::write(dst.join("manifest.jsonl"), format!("{row}\n"))?;
    assert!(verify(&dst).is_err());
    assert!(verify(&src)?.ok());
    Ok(())
}

#[test]
fn reject_incomplete_changes_and_nested_destinations() -> io::Result<()> {
    let temp = sample()?;
    let src = temp.path().join("raw");
    let dst = temp.path().join("new");
    let export =
        |out: &std::path::Path| organize(&src, out, false, &Cancel::default(), |_, _, _| Ok(()));
    assert!(export(&src.join("child")).is_err());
    let backup = temp.path().join("original");
    let r = export(&backup)?;
    assert_eq!(r.times_set, 0);
    assert!(verify(&backup)?.ok());
    fs::write(src.join("f0000000000000000.estimated.project"), b"changed")?;
    assert!(export(&dst).is_err());
    assert!(!dst.exists());
    Ok(())
}
