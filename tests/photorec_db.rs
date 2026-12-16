//! Independent file_DB.c and file_berkeley.c selections on one regular image.
use rescue::{Cancel, Finding, Integrity, Options, photorec_cmd, photorec_session, run};
use std::{fs, io, path::Path, process::Command};

const UPPER: &[usize] = &[8, 32];
const LOWER: &[usize] = &[16, 24, 40, 48];
const BOTH: &[usize] = &[8, 16, 24, 32, 40, 48];

fn fixture() -> Vec<u8> {
    let mut data = vec![0; 272 * 512];
    for &sector in UPPER {
        let at = sector * 512;
        data[at..at + 6].copy_from_slice(b"\x19\x01\0\x08\x02 ");
    }
    // All four registered little-endian Berkeley hash and B-tree versions.
    for (i, &sector) in LOWER.iter().enumerate() {
        let at = sector * 512 + 12;
        let magic = if i < 2 { 0x061561u32 } else { 0x053162 };
        data[at..at + 4].copy_from_slice(&magic.to_le_bytes());
        data[at + 4] = 8 + (i % 2) as u8;
    }
    data
}

fn check(dir: &Path, data: &[u8], sectors: &[usize], uppercase: bool) -> io::Result<()> {
    let manifest = fs::read_to_string(dir.join("manifest.jsonl"))?;
    assert_eq!(manifest.lines().count(), sectors.len());
    for (i, line) in manifest.lines().enumerate() {
        let hit: Finding = serde_json::from_str(line)?;
        let start = sectors[i] * 512;
        let end = sectors.get(i + 1).map_or(data.len(), |n| n * 512);
        let suffix = if uppercase && UPPER.contains(&sectors[i]) {
            "DB"
        } else {
            "db"
        };
        assert_eq!(hit.extension, suffix);
        assert_eq!(hit.integrity, Integrity::Estimated);
        assert_eq!(hit.offset, start as u64);
        assert_eq!(hit.size, (end - start) as u64);
        let path = dir.join(hit.filename.unwrap());
        assert_eq!(path.extension().unwrap(), suffix);
        assert_eq!(fs::read(path)?, data[start..end]);
    }
    Ok(())
}

fn compare(reference: bool) -> io::Result<()> {
    let data = fixture();
    let cancel = Cancel::default();
    for (selection, sectors, saved) in [
        ("DB,enable", UPPER, false),
        ("db,enable", LOWER, false),
        ("db,enable,fileopt,db,disable,DB,enable", UPPER, false),
        ("DB,enable,fileopt,db,enable,DB,disable", LOWER, false),
        ("DB,enable,db,enable", BOTH, false),
        ("db,enable,DB,enable,db,disable", UPPER, true),
        ("DB,enable,db,enable,DB,disable", LOWER, true),
    ] {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let image = dir.join("fixture.img");
        fs::write(&image, &data)?;
        let out = dir.join("rust");
        let settings =
            format!("partition_none,255,blocksize,512,fileopt,everything,disable,{selection}");
        let script = format!("{settings},wholespace,search");
        let command = if saved {
            let text = format!(
                "#1797415891\nfixture.img {settings},options,paranoid,keep_corrupted_file_no,wholespace,search,status=ext2_off,inter\n0-271\n"
            );
            let mut bytes = text.into_bytes();
            bytes.resize(bytes.len() + 40960, 0);
            let path = dir.join("photorec.ses");
            fs::write(&path, &bytes)?;
            photorec_session::run(
                &image,
                &path,
                512,
                Some(&out),
                &Options::default(),
                &cancel,
                |_| {},
            )?;
            assert_eq!(fs::read(path)?, bytes);
            "resume"
        } else {
            let mut opts = photorec_cmd::parse(&script)?.resolve(&image, 512, &cancel)?;
            // Both enabled keeps the combined native key and suffix policy.
            opts.photorec_compat = sectors == BOTH;
            run(&image, Some(&out), &opts, &cancel, |_| {})?;
            script.as_str()
        };
        check(&out, &data, sectors, true)?;
        if reference {
            let bin = std::env::var_os("REFERENCE_BIN").unwrap();
            let exe = Path::new(&bin).join("photorec").canonicalize()?;
            let result = Command::new(exe)
                .current_dir(dir)
                .env("HOME", dir)
                .args(["/d", "out", "/cmd", "fixture.img", command])
                .output()?;
            assert!(result.status.success(), "{selection}");
            let reference = dir.join("out.1");
            let files = fs::read_dir(&reference)?
                .filter(|e| e.as_ref().unwrap().file_name() != "report.xml")
                .count();
            assert_eq!(files, sectors.len(), "{selection}");
            for (i, &sector) in sectors.iter().enumerate() {
                let suffix = if UPPER.contains(&sector) { "DB" } else { "db" };
                let path = reference.join(format!("f{sector:07}.{suffix}"));
                let end = sectors.get(i + 1).map_or(data.len(), |n| n * 512);
                assert_eq!(fs::read(path)?, data[sector * 512..end], "{selection}");
            }
        }
        assert_eq!(fs::read(image)?, data);
    }
    Ok(())
}

#[test]
fn separate_registrations_control_starts_and_estimate_ends() -> io::Result<()> {
    compare(false)
}

#[test]
#[ignore = "requires a trusted noninteractive pinned PhotoRec build in REFERENCE_BIN"]
fn compare_scripts_and_sessions_with_photorec() -> io::Result<()> {
    compare(true)
}

#[cfg(feature = "cli")]
#[test]
fn native_format_still_includes_both_registrations() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let data = fixture();
    fs::write(tmp.path().join("disk.img"), &data)?;
    for (key, sectors, dst) in [
        ("db", BOTH, "all"),
        ("+db", LOWER, "lower"),
        ("+DB", UPPER, "upper"),
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_rescue"))
            .current_dir(tmp.path())
            .args([
                "--quiet",
                "recover",
                "disk.img",
                "--extended",
                "--formats",
                key,
                "-o",
                dst,
            ])
            .output()?;
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        check(&tmp.path().join(dst), &data, sectors, key == "+DB")?;
    }
    Ok(())
}

#[test]
fn overlapping_registrations_use_only_the_selected_boundary_and_resume_rules() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let image = tmp.path().join("overlap.img");
    let mut data = vec![0; 4096];
    data[..6].copy_from_slice(b"\x19\x01\0\x08\x02 ");
    // Also a complete two-page Berkeley hash database starting at byte zero.
    data[12..20].copy_from_slice(b"\x61\x15\x06\0\x09\0\0\0");
    data[20..24].copy_from_slice(&512u32.to_le_bytes());
    data[25] = 8;
    data[32] = 1;
    data[520] = 1;
    fs::write(&image, data)?;
    let cancel = Cancel::default();
    // Prime the unrestricted extended scanner before the two filtered searches.
    run(
        &image,
        None,
        &Options {
            extended: true,
            ..Options::default()
        },
        &cancel,
        |_| {},
    )?;
    let mut opts =
        photorec_cmd::parse("partition_none,fileopt,everything,disable,DB,enable,search")?
            .resolve(&image, 512, &cancel)?;
    let previous = tmp.path().join("first");
    let mut hits = vec![];
    let mut collect = |e| {
        if let rescue::Event::Found(f) = e {
            hits.push((f.extension, f.integrity, f.size));
        }
    };
    run(&image, Some(&previous), &opts, &cancel, &mut collect)?;
    opts.formats = vec!["+db".into()];
    run(&image, None, &opts, &cancel, &mut collect)?;
    assert_eq!(
        hits,
        [
            ("DB".into(), Integrity::Estimated, 4096),
            ("db".into(), Integrity::Structural, 1024),
        ]
    );
    let next = tmp.path().join("next");
    let error = rescue::resume_targeted(&image, &previous, &next, &opts, &[], &[], &cancel, |_| {})
        .unwrap_err();
    assert!(error.to_string().contains("settings differ"));
    assert!(!next.exists());
    Ok(())
}
