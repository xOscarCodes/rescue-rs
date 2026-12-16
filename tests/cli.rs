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
