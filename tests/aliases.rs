#![cfg(feature = "cli")]
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const RESCUE: &str = env!("CARGO_BIN_EXE_rescue");

fn invoke(bin: &str, dir: &Path, args: &[&str]) -> Output {
    Command::new(bin)
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

fn run(bin: &str, dir: &Path, args: &[&str]) -> String {
    let out = invoke(bin, dir, args);
    assert!(out.status.success(), "{args:?} {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn fixture(dir: &Path) -> Vec<u8> {
    let mut img = vec![0; 4 << 20];
    img[510..512].copy_from_slice(&[0x55, 0xaa]);
    img[450] = 0x83;
    img[454..458].copy_from_slice(&2048u32.to_le_bytes());
    img[458..462].copy_from_slice(&4096u32.to_le_bytes());
    for (i, b) in img[1048576..1048576 + 131072].iter_mut().enumerate() {
        *b = (i % 251) as u8;
    }
    fs::write(dir.join("disk.img"), &img).unwrap();
    img
}

#[test]
fn default_switches_and_literal_operands() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    for flag in ["/h", "-?", "-help", "/?"] {
        assert!(run(RESCUE, dir, &["/nosetlocale", flag, "-nolog"]).contains("Usage:"));
    }
    for flag in ["/version", "-version", "/v", "-v"] {
        assert!(
            run(RESCUE, dir, &["/nolog", "-nosetlocale", flag]).contains(env!("CARGO_PKG_VERSION"))
        );
    }
    let img = vec![42; 4097];
    fs::write(dir.join("--quiet"), &img).unwrap();
    run(
        RESCUE,
        dir,
        &[
            "/nolog",
            "/cmd",
            "--quiet",
            "partition_none,advanced,255,copy",
            "/nosetlocale",
            "/d",
            "--json",
        ],
    );
    assert_eq!(fs::read(dir.join("--json")).unwrap(), img);
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
}

#[test]
fn list_and_explicit_exports() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let img = fixture(dir);
    let image = dir.join("disk.img");
    let path = image.to_str().unwrap();
    for flag in ["/list", "-list", "-l"] {
        let text = run(
            RESCUE,
            dir,
            &["/safe", flag, path, "-nolog", "/nosetlocale"],
        );
        assert!(text.contains("0/32/33\t0/97/33"));
    }
    let text = run(
        RESCUE,
        dir,
        &["--json", "/nolog", "-lu", "-backup", path, "--output=table"],
    );
    let rows: Vec<serde_json::Value> = text
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["geometry"]["ranges"][0]["end_lba"], 6143);
    assert_eq!(rows[1]["sha256"].as_str().unwrap().len(), 64);
    assert!(
        fs::read_to_string(dir.join("table"))
            .unwrap()
            .contains("Id=83, P")
    );
    run(RESCUE, dir, &["-saveheader", "-o", "headers", "--", path]);
    assert_eq!(
        &fs::read(dir.join("headers")).unwrap()[512..],
        &img[1048576..1048576 + 131072]
    );
    assert_eq!(fs::read(image).unwrap(), img);
    assert_eq!(fs::read_dir(dir).unwrap().count(), 3);
}

#[test]
fn no_implicit_writes_and_no_overwrites() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let img = fixture(dir);
    fs::write(dir.join("existing"), b"keep").unwrap();
    for args in [
        &["/list"][..],
        &["/list", "/backup", "disk.img"],
        &["/saveheader", "disk.img"],
        &["/list", "disk.img", "-o", "file"],
        &["-lu", "/backup", "/saveheader", "disk.img", "-o", "file"],
        &["/backup", "disk.img", "-o", "existing"],
        &["/saveheader", "disk.img", "-o", "disk.img"],
        &["/backup", "disk.img", "-o", "one", "-o", "two"],
        &["/list", "/log", "disk.img", "/backup", "-o", "out"],
        &[
            "/cmd",
            "disk.img",
            "partition_none,advanced,255,copy",
            "/d",
            "copy",
            "/debug",
        ],
    ] {
        assert!(!invoke(RESCUE, dir, args).status.success(), "{args:?}");
    }
    assert_eq!(fs::read(dir.join("existing")).unwrap(), b"keep");
    assert_eq!(fs::read(dir.join("disk.img")).unwrap(), img);
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
}

#[test]
#[ignore = "requires pinned TESTDISK_BIN and PHOTOREC_BIN"]
fn compare_native_aliases() {
    let td = std::env::var("TESTDISK_BIN").unwrap();
    let ph = std::env::var("PHOTOREC_BIN").unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    for tool in [&td, &ph] {
        for flag in ["/h", "-?", "/version", "-v"] {
            let args = ["/nolog", "/nosetlocale", flag];
            let native = run(tool, dir, &args);
            let rust = run(RESCUE, dir, &args);
            if matches!(flag, "/h" | "-?") {
                assert!(native.contains("Usage:") && rust.contains("Usage:"));
            } else {
                assert!(
                    native.contains("Version: 7.3-WIP") && rust.contains(env!("CARGO_PKG_VERSION"))
                );
            }
        }
    }
    let img = fixture(dir);
    for flag in ["-l", "/list", "-lu"] {
        let args = ["/nosetlocale", "/nolog", flag, "disk.img"];
        let native = run(&td, dir, &args);
        let rust = run(RESCUE, dir, &args);
        let row = native.lines().find(|s| s.contains("P Linux")).unwrap();
        let coords = row.split_whitespace().skip(3).collect::<Vec<_>>();
        let expected = if flag == "-lu" {
            coords.join("\t")
        } else {
            format!("{}\t{}", coords[..3].join("/"), coords[3..6].join("/"))
        };
        assert!(rust.contains(&expected), "{native} {rust}");
    }
    for (flag, name) in [("/backup", "backup.log"), ("/saveheader", "header.log")] {
        run(&td, dir, &["/nolog", "-lu", flag, "disk.img"]);
        let dest = format!("rust-{name}");
        run(
            RESCUE,
            dir,
            &["/nolog", "-lu", flag, "disk.img", "-o", &dest],
        );
        let native = fs::read(dir.join(name)).unwrap();
        let rust = fs::read(dir.join(dest)).unwrap();
        if flag == "/backup" {
            let rows = |b: &[u8]| {
                String::from_utf8_lossy(b)
                    .lines()
                    .skip(1)
                    .collect::<String>()
            };
            assert!(!rows(&native).is_empty());
            assert_eq!(rows(&native), rows(&rust));
        } else {
            assert_eq!(native.len(), 512 + 131072);
            assert!(native[512..] == rust[512..]);
        }
    }
    assert_eq!(fs::read(dir.join("disk.img")).unwrap(), img);
    assert_eq!(fs::read_dir(dir).unwrap().count(), 5);
}

#[test]
fn unicode_image_and_export_paths() {
    export_paths(
        Path::new("données 検査.img"),
        Path::new("résultat 試験.log"),
    );
}

// APFS rejects invalid UTF-8 at rename. The Unix parser test exercises
// the raw bytes on Apple systems without requiring disk support.
#[cfg(all(unix, not(target_vendor = "apple")))]
#[test]
fn non_utf8_image_and_export_paths() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    export_paths(
        Path::new(OsStr::from_bytes(b"disk-\xff")),
        Path::new(OsStr::from_bytes(b"table-\xfe")),
    );
}

fn export_paths(image_name: &Path, table_name: &Path) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let original = fixture(dir);
    let image = dir.join(image_name);
    let table = dir.join(table_name);
    fs::rename(dir.join("disk.img"), &image).unwrap();
    let out = Command::new(RESCUE)
        .current_dir(dir)
        .args(["-l", "/backup", "-o"])
        .arg(&table)
        .arg(&image)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(fs::read_to_string(table).unwrap().contains("Id=83, P"));
    assert!(fs::read(image).unwrap() == original);
}

#[test]
fn photorec_switches_around_destination() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fixture(dir);
    run(
        RESCUE,
        dir,
        &[
            "-nolog",
            "-d",
            "photos",
            "/nosetlocale",
            "/cmd",
            "disk.img",
            "partition_none,fileopt,everything,disable,jpg,enable,wholespace,search",
        ],
    );
    assert!(dir.join("photos").is_dir());
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
}
