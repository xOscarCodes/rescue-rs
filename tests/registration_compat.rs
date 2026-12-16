//! The label at byte zero, the checked label and the recoverable prefix
//! are three different questions, including for the same PhotoRec callback.
use rescue::{Cancel, Event, IdentifyRequest, Integrity, Options, run};
use std::{fs, io, path::PathBuf, process::Command};

const LEAD: usize = 65536;
const END: usize = LEAD + 16384;
const PNG: &str = "89504e470d0a1a0a0000000d4948445200000001000000010802000000907753de0000000c49444154789c63f8ffff3f0005fe02fe0def46b80000000049454e44ae426082";

fn decode(data: &str) -> Vec<u8> {
    (0..data.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&data[i..i + 2], 16).unwrap())
        .collect()
}

fn compare(reference: Option<PathBuf>) -> io::Result<()> {
    let rules: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("../src/signatures.json"))?;
    let png = decode(PNG);
    let cancel = Cancel::default();
    for (i, plain, checked, size) in [
        (0, "1cd", false, 0),
        (19, "amr", true, 38),
        (42, "Ticket.bin", false, 0),
        (62, "cow", true, 0),
        (129, "evt", true, 48),
        (239, "iso", false, 0),
        (242, "jks", true, END),
        (245, "jsonlz4", true, END),
        (409, "rar", true, END),
        (410, "rar", true, END),
        (420, "rm", true, END),
        (482, "cue", false, 0),
        (514, "SeeNezSST", true, 107),
        (541, "ics", true, 107),
        (544, "mbox", true, 107),
        (555, "xml", true, 221),
        (560, "xmp", true, 107),
        (744, "wad", true, 0),
        (784, "xz", true, 223),
    ] {
        let rule = &rules[i];
        let hint = rule["hint"].as_str().unwrap();
        let key = rule["key"].as_str().unwrap();
        let offset = rule["offset"].as_u64().unwrap() as usize;
        let magic = decode(rule["hex"].as_str().unwrap());
        let mut data = vec![0xa5; END + 81920];
        data[offset..offset + magic.len()].copy_from_slice(&magic);
        match i {
            19 => data[6] = 0x38,
            482 => data[7] = 1,
            514 | 541 | 544 | 560 => data[107] = 0,
            555 => data[220] = b'>',
            784 => data[221..223].copy_from_slice(b"YZ"),
            _ => (),
        }
        let tmp = tempfile::tempdir()?;
        let img = tmp.path().join("probe.dd");
        fs::write(&img, &data[..LEAD])?;
        for check in [false, true] {
            let expected = (!check || checked).then_some(plain);
            let req = IdentifyRequest {
                hints: vec![hint.into()],
                check,
                ..Default::default()
            };
            let mut seen = false;
            req.run(std::slice::from_ref(&img), &cancel, |_, _, hit| {
                seen = true;
                assert_eq!(
                    hit.as_ref().map(|h| h.extension.as_str()),
                    expected,
                    "{i}, checked={check}"
                );
                if let Some(hit) = hit {
                    assert_eq!(hit.size, None, "{i}");
                    if matches!(i, 0 | 42 | 62 | 744) {
                        assert_eq!(hit.integrity, None, "{i}");
                    }
                }
                Ok(())
            })?;
            assert!(seen);
            if let Some(dir) = &reference {
                let mut cmd = Command::new(dir.join("fidentify"));
                cmd.current_dir(tmp.path())
                    .env("HOME", tmp.path())
                    .arg(format!("+{hint}"));
                if check {
                    cmd.arg("--check");
                }
                let out = cmd.arg("probe.dd").output()?;
                assert!(out.status.success());
                let text = String::from_utf8(out.stdout).unwrap();
                assert_eq!(
                    text.split_ascii_whitespace().nth(1),
                    Some(expected.unwrap_or("unknown")),
                    "{i}"
                );
            }
        }
        data[END..END + png.len()].copy_from_slice(&png);
        data[END + png.len()..].fill(0);
        fs::write(&img, &data)?;
        let opts = Options {
            formats: vec![key.into(), "png".into()],
            photorec_compat: true,
            alignment: Some(512),
            threads: 1,
            ..Default::default()
        };
        let mut hits = vec![];
        let dest = tmp.path().join("saved");
        run(&img, Some(&dest), &opts, &cancel, |event| {
            if let Event::Found(hit) = event {
                hits.push(hit);
            }
        })?;
        assert_eq!(hits.len(), 1 + usize::from(size > 0), "{i}");
        let last = hits.last().unwrap();
        assert_eq!(last.offset, END as u64);
        assert_eq!(last.extension, "png");
        if size > 0 {
            assert_eq!(hits[0].offset, 0);
            assert_eq!(hits[0].extension, plain, "{i}");
            assert_eq!(hits[0].size, size as u64, "{i}");
            assert_eq!(hits[0].integrity, Integrity::Estimated, "{i}");
            assert_eq!(
                fs::read(dest.join(hits[0].filename.as_ref().unwrap()))?,
                &data[..size]
            );
        }
        assert_eq!(fs::read(&img)?, data);
    }
    Ok(())
}

#[test]
fn labels_checks_and_bounded_estimates() -> io::Result<()> {
    compare(None)
}

#[test]
#[ignore = "requires pinned fidentify"]
fn compare_pinned_labels() -> io::Result<()> {
    compare(Some(
        PathBuf::from(std::env::var_os("REFERENCE_BIN").expect("set REFERENCE_BIN"))
            .canonicalize()?,
    ))
}
