#![cfg(feature = "cli")]
use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn run(dir: &Path, args: &[&str], status: i32) -> Vec<Value> {
    let out = Command::new(env!("CARGO_BIN_EXE_rescue"))
        .current_dir(dir)
        .arg("--json")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(status),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}

#[test]
fn scan_recover_verify() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let original = b"xxUniqueMarker42....";
    fs::write(d.join("img"), original).unwrap();
    fs::write(d.join("extra.sig"), "demofile 0 \"UniqueMarker42\"\n").unwrap();
    let flags = [
        "img",
        "--signature-file",
        "extra.sig",
        "--formats",
        "demofile,png",
        "--threads",
        "2",
        "--chunk-size",
        "8",
        "--offset",
        "1",
    ];
    let events = run(d, &[&["scan"][..], &flags].concat(), 0);
    assert!(events.iter().any(|e| e["event"] == "progress"));
    assert_eq!(events.last().unwrap()["data"]["files"], 1);
    let args = [&["recover", "-o", "out", "--quiet"][..], &flags].concat();
    let events = run(d, &args, 0);
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["event"], "found");
    assert_eq!(events[0]["data"]["offset"], 2);
    assert_eq!(events[1]["event"], "summary");
    assert_eq!(events[1]["data"]["range_offset"], 1);
    run(d, &args, 1);
    run(d, &["verify", "out"], 0);
    let file = events[0]["data"]["filename"].as_str().unwrap();
    fs::write(d.join("out").join(file), "tampered").unwrap();
    assert_eq!(run(d, &["verify", "out"], 1)[0]["failed"], 1);
    assert_eq!(fs::read(d.join("img")).unwrap(), original);
}

#[test]
fn commands_and_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    fs::write(d.join("img"), [0; 4096]).unwrap();
    assert_eq!(run(d, &["inspect", "img"], 0)[0]["size"], 4096);
    let export = [
        "export", "img", "--offset", "1", "--length", "3", "-o", "part",
    ];
    assert_eq!(run(d, &export, 0)[0]["sha256"].as_str().unwrap().len(), 64);
    run(d, &export, 1);
    assert_eq!(fs::read(d.join("part")).unwrap(), [0; 3]);
    assert!(run(d, &["formats"], 0)[0].is_array());
    run(d, &["repair-gpt", "img", "-o", "copy"], 1);
    run(d, &["deleted", "img"], 1);
    run(d, &["undelete", "img", "--entry", "32", "-o", "file"], 1);
    run(d, &["recover", "img"], 2);
    run(d, &["scan", "img", "--threads", "0"], 1);
    for label in ["a", "b"] {
        let path = d.join(label);
        fs::create_dir(&path).unwrap();
        fs::write(path.join("sample"), label.repeat(512)).unwrap();
    }
    assert_eq!(run(d, &["train", ".", "-o", "model"], 0)[0]["classes"], 2);
}

#[cfg(target_os = "linux")]
#[test]
fn full_stdout_is_an_io_failure() {
    let full = fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_rescue"))
        .args(["--json", "scan", "Cargo.toml"])
        .stdout(full)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("os error 28"), "{stderr}");
}

fn fat_image(dir: &Path) -> Vec<u8> {
    let mut image = vec![0; 256 * 512];
    let b = &mut image[32768..];
    b[510..512].copy_from_slice(&[85, 170]);
    b[12..18].copy_from_slice(&[2, 1, 1, 0, 2, 16]);
    b[19] = 128;
    b[21] = 0xf8;
    b[22] = 1;
    for table in [512, 1024] {
        // Cluster 2 allocated, cluster 3 free.
        b[table..table + 5].copy_from_slice(&[0xf8, 255, 255, 255, 15]);
    }
    for (i, name) in [b"LIVE    TXT", b"\xe5OST    TXT", b"\xe5EUSED  TXT"]
        .into_iter()
        .enumerate()
    {
        let entry = 1536 + i * 32;
        b[entry..entry + 11].copy_from_slice(name);
        b[entry + 11] = 32;
        b[entry + 26] = if i == 1 { 3 } else { 2 };
        b[entry + 28] = 14;
    }
    b[2048..2062].copy_from_slice(b"UniqueMarker42");
    b[2560..2574].copy_from_slice(b"UniqueMarker42");
    fs::write(dir.join("img"), &image).unwrap();
    image
}

#[test]
fn list_filter_and_recover() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let original = fat_image(d);
    let args = ["fs-list", "img", "--offset", "32768"];
    assert_eq!(run(d, &args, 0).len(), 3);
    assert_eq!(run(d, &[&args[..], &["--deleted"]].concat(), 0).len(), 2);
    let files = run(d, &[&args[..], &["--deleted", "--recoverable"]].concat(), 0);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["filesystem"], "fat");
    assert_eq!(files[0]["deleted"], true);
    let id = files[0]["id"].to_string();
    let cmd = [
        "fs-recover",
        "img",
        "--offset",
        "32768",
        "--id",
        &id,
        "-o",
        "saved",
    ];
    assert_eq!(run(d, &cmd, 0)[0]["sha256"].as_str().unwrap().len(), 64);
    run(d, &cmd, 1);
    assert_eq!(fs::read(d.join("saved")).unwrap(), b"UniqueMarker42");
    assert_eq!(fs::read(d.join("img")).unwrap(), original);
}

#[test]
fn rebuild_selected_volume() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let original = fat_image(d);
    for scheme in ["mbr", "gpt"] {
        let args = [
            "rebuild",
            "img",
            "--scheme",
            scheme,
            "--volumes",
            "32768",
            "-o",
            scheme,
        ];
        assert_eq!(run(d, &args, 0)[0]["rebuilt"], true);
        run(d, &args, 1);
        let info = run(d, &["inspect", scheme], 0);
        assert_eq!(info[0]["scheme"], scheme.to_uppercase());
        assert_eq!(info[0]["partitions"][0]["offset"], 32768);
    }
    run(
        d,
        &[
            "rebuild",
            "img",
            "--scheme",
            "mbr",
            "--volumes",
            "32768,32768",
            "-o",
            "invalid",
        ],
        1,
    );
    assert!(!d.join("invalid").exists());
    assert_eq!(fs::read(d.join("img")).unwrap(), original);
}

#[test]
fn fragment_recovery() {
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let mut encoder = GzEncoder::new(Vec::new(), Compression::none());
    encoder.write_all(&[42; 1500]).unwrap();
    let raw = encoder.finish().unwrap();
    fs::write(
        d.join("img"),
        [&raw[..1024], &[11; 1024], &raw[1024..]].concat(),
    )
    .unwrap();
    let args = [
        "img",
        "--quiet",
        "--formats",
        "gz",
        "--fragments",
        "--fragment-block-size",
        "1024",
    ];
    let events = run(d, &[&["recover", "-o", "out"][..], &args].concat(), 0);
    assert_eq!(events[0]["data"]["fragments"][1]["offset"], 2048);
    assert_eq!(events[1]["data"]["fragmented"], 1);
    assert_eq!(events[1]["data"]["fragment_block_size"], 1024);
    let path = events[0]["data"]["filename"].as_str().unwrap();
    assert_eq!(fs::read(d.join("out").join(path)).unwrap(), raw);
    run(d, &["scan", "img", "--fragment-block-size", "1024"], 2);
    run(
        d,
        &["scan", "img", "--fragments", "--fragment-block-size", "600"],
        1,
    );
}

#[test]
fn scan_free_clusters_only() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    fat_image(d);
    fs::write(d.join("extra.sig"), "demofile 0 \"UniqueMarker42\"\n").unwrap();
    let events = run(
        d,
        &[
            "scan",
            "img",
            "--offset",
            "32768",
            "--length",
            "65536",
            "--quiet",
            "--signature-file",
            "extra.sig",
            "--formats",
            "demofile",
            "--unallocated",
        ],
        0,
    );
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["data"]["offset"], 32768 + 2560);
    assert_eq!(events[1]["data"]["skipped_allocated"], 2560);
}

#[test]
fn assemble_mapped_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    fs::write(d.join("src"), b"world   hello ").unwrap();
    fs::write(
        d.join("map.json"),
        br#"[{"offset":8,"size":6},{"offset":0,"size":5}]"#,
    )
    .unwrap();
    let args = ["assemble", "src", "--map", "map.json", "-o", "out"];
    run(d, &args, 1);
    let mut checked = args.to_vec();
    checked.extend([
        "--sha256",
        "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9",
    ]);
    assert_eq!(run(d, &checked, 0)[0]["bytes"], 11);
    assert_eq!(fs::read(d.join("out")).unwrap(), b"hello world");
}

#[test]
fn tga_only_carves_aligned_supported_images_with_a_footer() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let mut img = vec![0; 7 + 512 * 9];
    let mut samples = Vec::new();
    for (i, kind) in [2, 3, 10, 11].into_iter().enumerate() {
        let mut b = vec![0; 12];
        b[0] = 2;
        b[2] = kind;
        let color = matches!(kind, 2 | 10);
        b.extend([1, 0, 1, 0, if color { 24 } else { 8 }, 0x20]);
        b.extend(b"ID");
        if kind >= 10 {
            b.push(0x80);
        }
        if color {
            b.extend([7, 8, 9]);
        } else {
            b.push(7);
        }
        b.extend([0; 8]);
        b.extend(b"TRUEVISION-XFILE.\0");
        let start = 7 + 512 * (i + 1);
        img[start..start + b.len()].copy_from_slice(&b);
        samples.push((start, b));
    }
    let first = &samples[0].1;
    // A valid image at an unaligned start, invalid layout, missing footer,
    // and zero-filled sectors must not be carved, even with --partial.
    let unaligned = 7 + 512 * 5 + 1;
    img[unaligned..unaligned + first.len()].copy_from_slice(first);
    img[7 + 512 * 6 + 2] = 2;
    let bad = 7 + 512 * 7;
    img[bad..bad + first.len() - 26].copy_from_slice(&first[..first.len() - 26]);
    fs::write(d.join("img"), &img).unwrap();
    fs::write(d.join("single"), first).unwrap();
    run(d, &["scan", "img", "--formats", "tga"], 1);
    for flags in [
        &["identify", "single", "--formats", "tga"][..],
        &["identify", "single", "--extended"][..],
    ] {
        assert_eq!(run(d, flags, 0)[0]["family"], "tga");
    }
    // With 257-byte chunks the first marker crosses a worker boundary.
    let results = run(
        d,
        &[
            "recover",
            "img",
            "--offset",
            "7",
            "--extended",
            "--formats",
            "tga",
            "--partial",
            "--quiet",
            "--chunk-size",
            "257",
            "--threads",
            "2",
            "-o",
            "photos",
        ],
        0,
    );
    let totals = &results.last().unwrap()["data"];
    assert_eq!(totals["candidates"], 5);
    assert_eq!(totals["rejected"], 1);
    assert_eq!(totals["files"], 4);
    for (event, (start, b)) in results.iter().zip(samples) {
        let info = &event["data"];
        assert_eq!(info["offset"], start);
        assert_eq!(info["extension"], "tga");
        assert_eq!(info["integrity"], "structural");
        assert_eq!(
            fs::read(d.join("photos").join(info["filename"].as_str().unwrap())).unwrap(),
            b
        );
    }
    run(d, &["verify", "photos"], 0);
}
