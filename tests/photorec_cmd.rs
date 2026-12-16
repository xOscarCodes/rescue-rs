use rescue::{Cancel, Event, photorec_cmd, run};
use std::{fs, process::Command};

#[path = "common/ext_cmd.rs"]
mod ext_cmd;

fn fixture() -> Vec<u8> {
    let mut image = vec![0; 136 * 1024];
    let png = "89504e470d0a1a0a0000000d4948445200000001000000010802000000907753de\
               0000000c49444154789c63f8ffff3f0005fe02fe0def46b80000000049454e44ae426082";
    for i in 0..png.len() / 2 {
        image[4096 + i] = u8::from_str_radix(&png[2 * i..2 * i + 2], 16).unwrap();
    }
    image[8192..8390].copy_from_slice(&ext_cmd::bmp());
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
        let script = format!(
            "partition_none,fileopt,everything,disable,{keys},blocksize,512,wholespace,search"
        );
        compare_files(&bytes, &script, expected, reference);
    }
}

fn compare_files(bytes: &[u8], script: &str, expected: Vec<&[u8]>, reference: bool) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    let src = base.join("fixture.img");
    fs::write(&src, bytes).unwrap();
    let cancel = Cancel::default();
    let opts = photorec_cmd::parse(script)
        .unwrap()
        .resolve(&src, 512, &cancel)
        .unwrap();
    let out = base.join("rust");
    let mut files = vec![];
    run(&src, Some(&out), &opts, &cancel, |e| {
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
            .args(["/d", "recovered", "/cmd", "fixture.img", script])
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
        #[cfg(feature = "cli")]
        {
            let res = Command::new(env!("CARGO_BIN_EXE_rescue"))
                .current_dir(base)
                .args(["--quiet", "/d", "cli", "/cmd", "fixture.img", script])
                .output()
                .unwrap();
            assert!(
                res.status.success(),
                "{}",
                String::from_utf8_lossy(&res.stderr)
            );
            let dir = base.join("cli");
            let mut recovered: Vec<_> = fs::read_to_string(dir.join("manifest.jsonl"))
                .unwrap()
                .lines()
                .map(|row| {
                    let finding = serde_json::from_str::<rescue::Finding>(row).unwrap();
                    fs::read(dir.join(finding.filename.unwrap())).unwrap()
                })
                .collect();
            recovered.sort();
            assert_eq!(other, recovered, "{script}");
        }
    }
    assert_eq!(fs::read(src).unwrap(), bytes);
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

fn compare_ext(reference: bool) {
    let bytes = ext_cmd::volume();
    for (selection, offsets) in [
        ("ext2_group,0", vec![5120]),
        (
            "ext2_group,2,ext2_group,0,ext2_group,2",
            vec![5120, 5120 + 2 * ext_cmd::GROUP],
        ),
        ("ext2_inode,17", vec![5120 + ext_cmd::GROUP]),
        (
            "ext2_inode,1,ext2_inode,33",
            vec![5120, 5120 + 2 * ext_cmd::GROUP],
        ),
        (
            "ext2_inode,17,blocksize,512",
            vec![5120 + ext_cmd::GROUP, 7680 + ext_cmd::GROUP],
        ),
    ] {
        let script =
            format!("partition_none,fileopt,everything,disable,bmp,enable,{selection},search");
        let expected = offsets.into_iter().map(|i| &bytes[i..i + 198]).collect();
        compare_files(&bytes, &script, expected, reference);
    }
}

#[test]
fn script_limits_ext_search_and_infers_alignment() {
    compare_ext(false);
}

#[test]
#[ignore = "requires a trusted pinned PhotoRec build in REFERENCE_BIN"]
fn compare_photorec_ext_commands() {
    compare_ext(true);
}

#[test]
fn ext_targets_cannot_be_ignored_or_combined_with_native_lists() {
    let bytes = ext_cmd::volume();
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("source.img");
    let dst = dir.path().join("output");
    fs::write(&image, &bytes).unwrap();
    let cmd =
        photorec_cmd::parse("partition_none,ext2_group,0,options,paranoid_bf,search").unwrap();
    let cancel = Cancel::default();
    assert!(run(&image, Some(&dst), &cmd.options, &cancel, |_| {}).is_err());
    let mut opts = cmd.resolve(&image, 512, &cancel).unwrap();
    assert_eq!(opts.alignment, Some(1024));
    assert_eq!(opts.fragment_block_size, 1024);
    assert!(rescue::run_targeted(&image, Some(&dst), &opts, &[1], &[], &cancel, |_| {}).is_err());
    opts.ext_selection = Some(photorec_cmd::ExtSelection::Groups(vec![]));
    assert!(run(&image, Some(&dst), &opts, &cancel, |_| {}).is_err());
    assert!(!dst.exists());
}

#[cfg(feature = "cli")]
#[test]
fn cli_resumes_only_the_same_ext_selection_within_the_chosen_slot() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let volume = ext_cmd::volume();
    let base = 8 * 4096;
    let mut bytes = vec![0; base + 200 * 4096];
    bytes[450] = 0x83;
    bytes[454..458].copy_from_slice(&8u32.to_le_bytes());
    bytes[458..462].copy_from_slice(&193u32.to_le_bytes());
    bytes[510..512].copy_from_slice(&[85, 170]);
    bytes[base..base + volume.len()].copy_from_slice(&volume);
    let path = root.join("disk.img");
    fs::write(&path, &bytes).unwrap();
    let recover = |last, dest: &str, extra: &[&str]| {
        let script = format!(
            "partition_i386,1,ext2_group,0,ext2_group,{last},fileopt,everything,disable,bmp,enable,search"
        );
        Command::new(env!("CARGO_BIN_EXE_rescue"))
            .current_dir(root)
            .args([
                "--quiet",
                "--json",
                "recover",
                "disk.img",
                "--sector-size",
                "4096",
                "-o",
                dest,
                "--photorec-cmd",
                &script,
            ])
            .args(extra)
            .output()
            .unwrap()
    };
    assert!(!recover(2, "prior", &["--max-files", "1"]).status.success());
    assert!(root.join("prior/resume.json").is_file());
    let resume = ["--continue-from", "prior"];
    assert!(!recover(1, "wrong", &resume).status.success());
    assert!(!root.join("wrong").exists());
    let result = recover(2, "saved", &resume);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let log = fs::read_to_string(root.join("saved/manifest.jsonl")).unwrap();
    let offsets: Vec<_> = log
        .lines()
        .map(|row| serde_json::from_str::<rescue::Finding>(row).unwrap().offset)
        .collect();
    assert_eq!(
        offsets,
        [
            (base + 5120) as u64,
            (base + 5120 + 2 * ext_cmd::GROUP) as u64
        ]
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
    // The image still contains all three groups, but the table now excludes the final block.
    bytes[458..462].copy_from_slice(&192u32.to_le_bytes());
    fs::write(&path, &bytes).unwrap();
    assert!(!recover(2, "overrun", &[]).status.success());
    assert!(!root.join("overrun").exists());
}
