use rescue::{Cancel, IdentifyRequest};
#[cfg(feature = "cli")]
use std::process::Command;
use std::{
    fs,
    io::{self, Read},
    path::PathBuf,
};

fn gif() -> &'static [u8] {
    b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\
    \0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;"
}

#[test]
fn explicit_inputs_preserve_unknowns_and_count_across_roots() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let regular = dir.path().join("first.E01");
    let child = dir.path().join("second");
    fs::create_dir(&child)?;
    fs::write(&regular, gif())?;
    fs::write(child.join("camera"), b"A:\\DCIM\\")?;
    let words = vec![regular, child];
    let mut request = IdentifyRequest {
        hints: vec!["ctg".into()],
        ..Default::default()
    };
    let mut result = Vec::new();
    let cancel = Cancel::default();
    assert_eq!(
        request.run(&words, &cancel, |i, p, hit| {
            result.push((i, p.to_owned(), hit));
            Ok(())
        })?,
        2
    );
    assert!(result[0].2.is_none());
    let label = result[1].2.as_ref().unwrap();
    assert_eq!(
        (result[1].0, result[1].1.to_str(), label.family.as_str()),
        (1, Some("camera"), "ctg")
    );
    assert!(label.integrity.is_none() && label.size.is_none());
    request.hints = vec!["gif".into()];
    request.max_files = 1;
    let mut visited = 0;
    assert!(
        request
            .run(&words, &cancel, |_, _, file| {
                visited += 1;
                assert_eq!(file.unwrap().extension, "gif");
                Ok(())
            })
            .is_err()
    );
    assert_eq!(visited, 1);
    request.hints.push("bad_selector".into());
    assert!(
        request
            .run(&words, &cancel, |_, _, _| panic!("invalid selector"))
            .is_err()
    );
    request.hints.clear();
    cancel.cancel();
    assert!(
        request
            .run(&words, &cancel, |_, _, _| panic!("cancelled"))
            .is_err()
    );
    Ok(())
}

#[cfg(feature = "cli")]
#[test]
fn classic_fidentify_and_partition_flags_are_read_only() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path();
    let invoke = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rescue"))
            .current_dir(path)
            .args(args)
            .output()
            .unwrap()
    };
    for flag in ["/version", "/v", "/help", "/h", "/?"] {
        assert!(invoke(&[flag]).status.success());
    }
    fs::write(path.join("+gif"), gif())?;
    let mut table = vec![0; 1024 * 512];
    table[510..512].copy_from_slice(&[85, 170]);
    table[450] = 0x83;
    table[454..458].copy_from_slice(&100u32.to_le_bytes());
    table[458..462].copy_from_slice(&401u32.to_le_bytes());
    fs::write(path.join("--image"), &table)?;
    let entries = invoke(&["-lu", "--image"]);
    assert!(entries.status.success());
    assert!(String::from_utf8_lossy(&entries.stdout).contains("100\t500\t401\t51200\t205312"));
    for flag in ["-l", "/list"] {
        let e = invoke(&[flag, "--image"]);
        assert!(e.status.success() && String::from_utf8_lossy(&e.stdout).contains("Start CHS"));
    }
    let e = invoke(&[
        "fidentify",
        "/check",
        "/time",
        "+gif",
        "--",
        "+gif",
        "--image",
    ]);
    assert!(e.status.success(), "{:?}", e.stderr);
    let result = String::from_utf8_lossy(&e.stdout);
    assert!(result.contains(&format!("+gif: gif file_size={}", gif().len())));
    assert!(result.contains("--image: unknown"));
    assert!(
        !invoke(&["fidentify", "+unknown", "--", "+gif"])
            .status
            .success()
    );
    assert_eq!(fs::read(path.join("--image"))?, table);
    assert_eq!(fs::read_dir(path)?.count(), 2);
    Ok(())
}

fn originals() -> io::Result<(tempfile::TempDir, Vec<PathBuf>)> {
    let tmp = tempfile::tempdir()?;
    let mut data = Vec::new();
    flate2::read::GzDecoder::new(&include_bytes!("../examples/sample/image.dd.gz")[..])
        .read_to_end(&mut data)?;
    let entries: Vec<(usize, String, usize, String)> =
        serde_json::from_slice(include_bytes!("../examples/sample/expected.json"))?;
    let mut paths = Vec::new();
    for (i, (at, _, size, _)) in entries.into_iter().enumerate() {
        let file = tmp.path().join(format!("case{i}"));
        fs::write(&file, &data[at..at + size])?;
        paths.push(file);
    }
    Ok((tmp, paths))
}

#[test]
fn labels_checks_and_time_on_sample_originals() -> io::Result<()> {
    let (_tmp, files) = originals()?;
    let expected = [
        "bmp", "gif", "gz", "jpg", "mp4", "pdf", "png", "sqlite", "tar", "tif", "wav", "webp",
        "zip",
    ];
    let request = IdentifyRequest {
        time: true,
        check: true,
        ..Default::default()
    };
    assert_eq!(
        request.run(&files, &Cancel::default(), |i, _, hit| {
            let label = hit.unwrap();
            assert_eq!(label.extension, expected[i]);
            if label.extension == "gz" {
                assert!(label.time.unwrap().ends_with('Z'));
            }
            if label.extension == "tar" {
                assert_eq!(label.size, Some(2560));
                assert_eq!(label.file_size, 10240);
            }
            Ok(())
        })?,
        13
    );
    Ok(())
}

#[cfg(feature = "cli")]
#[test]
#[ignore = "requires REFERENCE_BIN pointing to the pinned fidentify"]
fn labels_and_common_checked_sizes_match_fidentify() -> io::Result<()> {
    let (tmp, files) = originals()?;
    let reference = PathBuf::from(std::env::var_os("REFERENCE_BIN").unwrap())
        .join("fidentify")
        .canonicalize()?;
    let output = Command::new(reference)
        .current_dir(tmp.path())
        .env("TZ", "UTC")
        .args(["/check", "/time"])
        .args(files.iter().map(|p| p.file_name().unwrap()))
        .output()?;
    assert!(output.status.success());
    let raw = String::from_utf8(output.stdout).unwrap();
    let request = IdentifyRequest {
        time: true,
        check: true,
        ..Default::default()
    };
    let mut checked = 0;
    let mut dates = 0;
    request.run(&files, &Cancel::default(), |_, path, hit| {
        let label = hit.unwrap();
        let prefix = format!("{}: ", path.display());
        let mut parts = raw
            .lines()
            .find_map(|l| l.strip_prefix(&prefix))
            .unwrap()
            .split_whitespace();
        assert_eq!(parts.next().unwrap(), label.extension);
        for part in parts {
            if let Some(n) = part.strip_prefix("file_size=") {
                checked += 1;
                assert_eq!(label.size, Some(n.parse().unwrap()));
            }
            if let Some(stamp) = part.strip_prefix("time=") {
                let utc = stamp.strip_suffix("+0000").unwrap();
                assert_eq!(label.time.as_ref().unwrap().trim_end_matches('Z'), utc);
                dates += 1;
            }
        }
        Ok(())
    })?;
    assert_eq!((checked, dates), (11, 2));
    Ok(())
}

#[test]
fn early_header_priority_and_db_selectors_are_scoped_to_fidentify() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let name = temp.path().join("prefix");
    let check = |hints: &[&str], checked| -> io::Result<Option<String>> {
        let mut result = None;
        let request = IdentifyRequest {
            check: checked,
            hints: hints.iter().map(|h| h.to_string()).collect(),
            ..Default::default()
        };
        request.run(
            std::slice::from_ref(&name),
            &Cancel::default(),
            |_, _, hit| {
                result = hit.map(|h| h.extension);
                Ok(())
            },
        )?;
        Ok(result)
    };
    let mut prefix = [0; 1024];
    prefix[588..591].copy_from_slice(b"MLT");
    fs::write(&name, prefix)?;
    assert_eq!(check(&[], false)?.as_deref(), Some("dovecot"));
    assert_eq!(check(&[], true)?, None);
    assert_eq!(check(&["dsc"], true)?.as_deref(), Some("dsc"));
    prefix[..6].copy_from_slice(&[0x19, 1, 0, 8, 2, 32]);
    fs::write(&name, prefix)?;
    assert_eq!(check(&["db"], true)?, None);
    assert_eq!(check(&["DB"], true)?.as_deref(), Some("DB"));
    fs::write(&name, b"#!/bin/sh\0text elsewhere")?;
    assert_eq!(check(&[], true)?, None);
    fs::write(&name, b"#!/bin/sh\necho hello\n")?;
    assert_eq!(check(&[], true)?.as_deref(), Some("sh"));
    Ok(())
}

#[test]
fn gzip_prefixes_do_not_inherit_the_intact_checksum() -> io::Result<()> {
    let (_tmp, files) = originals()?;
    let gz = &files[2..3];
    // A partial match can leave buffered DEFLATE output when the
    // reference reaches its end marker. The size check then drops out.
    for (limit, accepted) in [
        (285, false),
        (286, true),
        (287, false),
        (288, false),
        (289, true),
        (297, true),
        (298, true),
    ] {
        let request = IdentifyRequest {
            hints: vec!["gz".into()],
            max_file_size: limit,
            check: true,
            ..Default::default()
        };
        request.run(gz, &Cancel::default(), |_, _, hit| {
            assert_eq!(hit.is_some(), accepted, "limit {limit}");
            if let Some(hit) = hit {
                assert_eq!(hit.extension, "gz");
                assert_eq!(hit.file_size, 298);
                assert_eq!(hit.size, (limit == 298).then_some(298));
                assert_eq!(
                    hit.integrity,
                    (limit == 298).then_some(rescue::Integrity::Checksum)
                );
            }
            Ok(())
        })?;
    }
    Ok(())
}
