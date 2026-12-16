use rescue::{Cancel, Event, photorec_cmd, run};
use std::{fs, process::Command};

fn fixture() -> Vec<u8> {
    let mut image = vec![0; 136 * 1024];
    let png = "89504e470d0a1a0a0000000d4948445200000001000000010802000000907753de\
               0000000c49444154789c63f8ffff3f0005fe02fe0def46b80000000049454e44ae426082";
    for i in 0..png.len() / 2 {
        image[4096 + i] = u8::from_str_radix(&png[2 * i..2 * i + 2], 16).unwrap();
    }
    let bmp = &mut image[8192..8390];
    bmp[..2].copy_from_slice(b"BM");
    for (offset, n) in [
        (2, 198),
        (10, 54),
        (14, 40),
        (18, 8),
        (22, 6),
        (26, 1),
        (28, 24),
        (34, 144),
    ] {
        bmp[offset] = n;
    }
    for (i, b) in bmp[54..].iter_mut().enumerate() {
        *b = (i % 48) as u8;
    }
    image
}

fn compare(reference: bool) {
    let bytes = fixture();
    for (keys, expected) in [
        ("png,enable", vec![&bytes[4096..4165]]),
        (
            "png,enable,bmp,enable,png,disable",
            vec![&bytes[8192..8390]],
        ),
        (
            "bmp,enable,png,enable",
            vec![&bytes[8192..8390], &bytes[4096..4165]],
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let src = base.join("fixture.img");
        fs::write(&src, &bytes).unwrap();
        let script = format!(
            "partition_none,fileopt,everything,disable,{keys},blocksize,512,wholespace,search"
        );
        let cmd = photorec_cmd::parse(&script).unwrap();
        let out = base.join("rust");
        let mut files = vec![];
        run(&src, Some(&out), &cmd.options, &Cancel::default(), |e| {
            if let Event::Found(f) = e {
                files.push(fs::read(out.join(f.filename.unwrap())).unwrap());
            }
        })
        .unwrap();
        files.sort();
        assert_eq!(files, expected, "{script}");
        if reference {
            let exe = std::path::PathBuf::from(std::env::var_os("REFERENCE_BIN").unwrap())
                .join("photorec")
                .canonicalize()
                .unwrap();
            let status = Command::new(exe)
                .current_dir(base)
                .env("HOME", base)
                .args(["/d", "recovered", "/cmd", "fixture.img", &script])
                .status()
                .unwrap();
            assert!(status.success());
            let mut other: Vec<_> = fs::read_dir(base.join("recovered.1"))
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|p| !p.ends_with("report.xml"))
                .map(|p| fs::read(p).unwrap())
                .collect();
            other.sort();
            assert_eq!(files, other, "{script}");
        }
        assert_eq!(fs::read(src).unwrap(), bytes);
    }
}

#[test]
fn script_selects_exact_files() {
    compare(false);
}

#[test]
#[ignore = "requires a trusted pinned PhotoRec build in REFERENCE_BIN"]
fn compare_photorec_cmd() {
    compare(true);
}

#[test]
fn explicit_alignment_respects_volume_origin_across_chunks() {
    let mut bytes = fixture();
    bytes.copy_within(4096..4165, 412);
    bytes.copy_within(4096..4165, 8192 + 512);
    let mut img = vec![0x5a; 33];
    img.extend_from_slice(&bytes);
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("grid.dd");
    fs::write(&path, img).unwrap();
    let mut opts = photorec_cmd::parse(
        "partition_none,blocksize,4096,fileopt,everything,disable,png,enable,search",
    )
    .unwrap()
    .options;
    opts.offset = 33;
    opts.threads = 3;
    opts.chunk_size = 4097;
    for (align, starts) in [
        (Some(4096), vec![4129]),
        (Some(512), vec![4129, 8737]),
        (None, vec![445, 4129, 8737]),
    ] {
        opts.alignment = align;
        let mut seen = vec![];
        run(&path, None, &opts, &Cancel::default(), |e| {
            if let Event::Found(f) = e {
                seen.push(f.offset)
            }
        })
        .unwrap();
        assert_eq!(seen, starts);
    }
    for bad in [0, 1, 128, 513, 131072, u32::MAX] {
        opts.alignment = Some(bad);
        assert!(run(&path, None, &opts, &Cancel::default(), |_| {}).is_err());
    }
}

#[cfg(feature = "cli")]
#[test]
fn cli_supports_classic_syntax_and_never_writes_for_an_invalid_script() {
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rescue"))
            .current_dir(dir.path())
            .args(["--quiet", "--json"])
            .args(args)
            .output()
            .unwrap()
    };
    let image = fixture();
    fs::write(dir.path().join("source.img"), &image).unwrap();
    let script = "partition_none,fileopt,everything,disable,png,enable,blocksize,4096,search";
    let out = run(&["/d", "--not-a-flag", "/cmd", "source.img", script]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let event: serde_json::Value =
        serde_json::from_slice(out.stdout.split(|b| *b == 10).next().unwrap()).unwrap();
    let saved = dir
        .path()
        .join("--not-a-flag")
        .join(event["data"]["filename"].as_str().unwrap());
    assert_eq!(fs::read(saved).unwrap(), image[4096..4165]);
    for bad in [
        "partition_none,advanced,list",
        "partition_gpt,4,search",
        "partition_none,1,search",
        "partition_none,fileopt,everything,disable,search",
        "partition_none,search,write",
    ] {
        assert!(
            !run(&["/d", "bad", "/cmd", "source.img", bad])
                .status
                .success()
        );
        assert!(!dir.path().join("bad").exists());
    }
    assert!(
        !run(&[
            "scan",
            "source.img",
            "--photorec-cmd",
            script,
            "--formats",
            "jpg"
        ])
        .status
        .success()
    );
    assert_eq!(fs::read(dir.path().join("source.img")).unwrap(), image);
}
