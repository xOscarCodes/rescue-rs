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
