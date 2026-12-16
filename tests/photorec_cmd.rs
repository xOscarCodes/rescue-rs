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

fn compare_files(
    bytes: &[u8],
    script: &str,
    expected: Vec<&[u8]>,
    reference: bool,
) -> Vec<rescue::Fragment> {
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
    let mut fragments = vec![];
    run(&src, Some(&out), &opts, &cancel, |e| {
        if let Event::Found(f) = e {
            fragments.extend(f.fragments);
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
    fragments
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

// Preserve the known-good one-pixel PNG. Put the joins inside one long,
// CRC-protected text chunk, before IDAT and its independently checked data.
fn indirect_png(size: usize) -> Vec<u8> {
    let original = &fixture()[4096..4165];
    let mut png = original[..33].to_vec();
    let text = [b"Comment\0".as_slice(), &vec![b'x'; size]].concat();
    png.extend((text.len() as u32).to_be_bytes());
    png.extend(b"tEXt");
    png.extend(text);
    png.extend(crc32fast::hash(&png[37..]).to_be_bytes());
    png.extend(&original[33..]);
    png
}

fn compare_indirect(reference: bool) {
    let png = indirect_png(23 * 1024);
    for (options, count) in [
        ("options,mode_ext2,blocksize,1024", 1),
        ("ext2_group,1", 2),
        ("ext2_inode,17", 3),
    ] {
        let mut bytes = ext_cmd::volume();
        let pos = ext_cmd::GROUP + 8192;
        let mut physical = png.clone();
        // Single indirect at block 12. Also test a double-indirect pattern
        // followed immediately by another pointer block.
        for &(at, stride) in [(12, 1u32), (18, 257), (18, 1)][..count].iter().rev() {
            let mut pointers = vec![0; 1024];
            for i in 0..6 {
                pointers[4 * i..4 * i + 4]
                    .copy_from_slice(&(300 + stride * i as u32).to_le_bytes());
            }
            physical.splice(at * 1024..at * 1024, pointers);
        }
        bytes[pos..pos + physical.len()].copy_from_slice(&physical);
        let script =
            format!("partition_none,fileopt,everything,disable,png,enable,{options},search");
        compare_files(&bytes, &script, vec![&png], reference);
    }
}

#[test]
fn script_recovers_indirect_blocks() {
    compare_indirect(false);
}

#[test]
#[ignore = "requires a trusted pinned PhotoRec build in REFERENCE_BIN"]
fn compare_photorec_indirect_blocks() {
    compare_indirect(true);
}

#[test]
#[ignore = "requires mke2fs and a trusted pinned PhotoRec build in REFERENCE_BIN"]
fn compare_indirect_real_ext2() {
    let dir = tempfile::tempdir().unwrap();
    let tree = dir.path().join("tree");
    fs::create_dir(&tree).unwrap();
    // 12 direct blocks plus a full 256-pointer single indirect table,
    // followed by the double-indirect table and its first child.
    let png = indirect_png(300 * 1024);
    fs::write(tree.join("picture.png"), &png).unwrap();
    let status = Command::new("mke2fs")
        .current_dir(dir.path())
        .args([
            "-q",
            "-t",
            "ext2",
            "-b",
            "1024",
            "-d",
            "tree",
            "volume.img",
            "8192",
        ])
        .status()
        .unwrap();
    assert!(status.success());
    let image = fs::read(dir.path().join("volume.img")).unwrap();
    let script = "partition_none,fileopt,everything,disable,png,enable,options,mode_ext2,blocksize,1024,search";
    let runs = compare_files(&image, script, vec![&png], true);
    assert_eq!(runs.len(), 3);
    assert_eq!(runs[0].size, 12 * 1024);
    assert_eq!(runs[1].size, 256 * 1024);
    assert_eq!(runs[1].offset, runs[0].offset + runs[0].size + 1024);
    assert_eq!(runs[2].offset, runs[1].offset + runs[1].size + 2048);
}

#[test]
fn indirect_scan_infers_grid_but_never_crosses_a_selected_group_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("volume.img");
    let png = indirect_png(23 * 1024);
    let mut bytes = ext_cmd::volume();
    let at = 1024 + ext_cmd::GROUP - 13 * 1024;
    let mut physical = png.clone();
    let mut block = vec![0; 1024];
    block[..4].copy_from_slice(&257u32.to_le_bytes());
    physical.splice(12 * 1024..12 * 1024, block);
    bytes[at..at + physical.len()].copy_from_slice(&physical);
    fs::write(&src, bytes).unwrap();
    let cancel = Cancel::default();
    for (scope, files) in [
        ("ext2_group,0", 0),
        ("ext2_group,0,ext2_group,2", 0),
        ("options,mode_ext2,paranoid", 1),
        ("ext2_inode,1,ext2_inode,17", 1),
    ] {
        let script = format!("partition_none,fileopt,everything,disable,png,enable,{scope},search");
        let opts = photorec_cmd::parse(&script)
            .unwrap()
            .resolve(&src, 512, &cancel)
            .unwrap();
        assert!(opts.mode_ext2 && !opts.fragments);
        assert_eq!(opts.alignment, Some(1024));
        let stats = run(&src, None, &opts, &cancel, |_| {}).unwrap();
        assert_eq!((stats.files, stats.fragmented), (files, files), "{scope}");
    }
}
