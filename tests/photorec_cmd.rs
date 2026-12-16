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
    compare_recovery(bytes, script, &expected, &expected, reference)
}

fn compare_recovery(
    bytes: &[u8],
    script: &str,
    expected: &[&[u8]],
    pinned_expected: &[&[u8]],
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
    let mut suffixes = vec![];
    run(&src, Some(&out), &opts, &cancel, |e| {
        if let Event::Found(f) = e {
            if opts.paranoid_no {
                assert_eq!(f.integrity, rescue::Integrity::Estimated);
                assert!(f.filename.as_ref().unwrap().contains(".estimated."));
                suffixes.push((f.extension, f.size));
            }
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
        let mut pinned_suffixes = vec![];
        let mut other: Vec<_> = fs::read_dir(base.join("recovered.1"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|p| !p.ends_with("report.xml"))
            .map(|p| {
                let data = fs::read(&p).unwrap();
                if opts.paranoid_no {
                    pinned_suffixes.push((
                        p.extension().unwrap().to_str().unwrap().to_owned(),
                        data.len() as u64,
                    ));
                }
                data
            })
            .collect();
        other.sort();
        suffixes.sort();
        pinned_suffixes.sort();
        assert_eq!(suffixes, pinned_suffixes, "{script}");
        assert_eq!(other, pinned_expected, "{script}");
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
            assert_eq!(files, recovered, "{script}");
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

// A 512-byte MBR with slot 1 spanning sectors 8..25. Include a bitmap
// before that slot and files on the edges of two low-memory scan chunks.
fn grid_fixture() -> Vec<u8> {
    let mut image = vec![0; 600 * 1024];
    image[450] = 0x83;
    image[454..458].copy_from_slice(&8u32.to_le_bytes());
    image[458..462].copy_from_slice(&17u32.to_le_bytes());
    image[510..512].copy_from_slice(&[85, 170]);
    for (id, at) in [
        17,
        512,
        4096,
        4608,
        8192,
        12288,
        256 * 1024,
        256 * 1024 + 512,
        512 * 1024,
    ]
    .into_iter()
    .enumerate()
    {
        let mut bmp = ext_cmd::bmp();
        bmp[197] = id as u8;
        image[at..at + bmp.len()].copy_from_slice(&bmp);
    }
    image
}

fn compare_search_options(reference: bool) {
    let image = grid_fixture();
    let all_sectors = &[512, 4096, 4608, 8192, 12288, 262144, 262656, 524288][..];
    let cases: &[(&str, &str, &[usize])] = &[
        (
            "none",
            "options,lowmem,expert,keep_corrupted_file,keep_corrupted_file_no,paranoid_bf,paranoid,search",
            all_sectors,
        ),
        (
            "none",
            "geometry,N,4096,search",
            &[4096, 8192, 12288, 262144, 524288],
        ),
        (
            "none",
            "geometry,C,1,H,2,S,9,N,512,blocksize,512,search",
            &all_sectors[..4],
        ),
        (
            "none",
            "geometry,N,4096,blocksize,512,search,65",
            &all_sectors[7..],
        ),
        ("none", "blocksize,4096,search,1", &[512, 4608, 262656]),
        (
            "none",
            "options,mode_ext2,search,status=ext2_off,16",
            &all_sectors[3..],
        ),
        ("none", "search,status=ext2_on,16", &all_sectors[3..]),
        ("i386,1", "geometry,N,4096,search", &[4096, 8192, 12288]),
        (
            "i386,1",
            "geometry,C,1,H,1,S,17,blocksize,512,search",
            &all_sectors[1..4],
        ),
        ("i386,1", "blocksize,512,search,16", &[8192, 12288]),
    ];
    for &(partition, options, offsets) in cases {
        let script =
            format!("partition_{partition},fileopt,everything,disable,bmp,enable,{options}");
        let expected = offsets.iter().map(|&i| &image[i..i + 198]).collect();
        compare_files(&image, &script, expected, reference);
    }

    // photorec.c:set_filename uses the sector number. When two BMPs occupy
    // the same 4 KiB sector, only the second remains in the reference build.
    // Rescue keeps both files with distinct names and absolute byte offsets.
    let script =
        "partition_none,fileopt,everything,disable,bmp,enable,geometry,N,4096,blocksize,512,search";
    let files: Vec<_> = all_sectors.iter().map(|&i| &image[i..i + 198]).collect();
    let pinned = [files[0], files[2], files[3], files[4], files[6], files[7]];
    compare_recovery(&image, script, &files, &pinned, reference);
}

#[test]
fn script_honors_geometry_and_absolute_start_sectors() {
    compare_search_options(false);
}

#[test]
fn lowmem_preserves_byte_search_and_expert_uses_the_table_sector_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("disk.dd");
    fs::write(&image, grid_fixture()).unwrap();
    let cancel = Cancel::default();
    for (mode, alignment, count) in [("lowmem", None, 9), ("lowmem,expert", Some(4096), 5)] {
        let script =
            format!("partition_none,fileopt,everything,disable,bmp,enable,options,{mode},search");
        let opts = photorec_cmd::parse(&script)
            .unwrap()
            .resolve(&image, 4096, &cancel)
            .unwrap();
        assert_eq!(opts.alignment, alignment);
        assert_eq!(
            run(&image, None, &opts, &cancel, |_| {}).unwrap().files,
            count
        );
    }
}

#[test]
fn implicit_cylinders_round_complete_sectors_and_never_expand_the_image() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("partial.dd");
    fs::write(&image, [0u8; 1025]).unwrap();
    for (sectors, length) in [(2, 1024), (3, 1025)] {
        let script = format!("partition_none,geometry,H,1,S,{sectors},search");
        let opts = photorec_cmd::parse(&script)
            .unwrap()
            .resolve(&image, 512, &Cancel::default())
            .unwrap();
        assert_eq!(opts.length, Some(length));
    }
}

#[test]
#[ignore = "requires a trusted noninteractive pinned PhotoRec build in REFERENCE_BIN"]
fn compare_photorec_search_options() {
    compare_search_options(true);
}

#[test]
fn script_rejects_out_of_range_starts_and_geometry_before_scanning() {
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("disk.dd");
    fs::write(&image, grid_fixture()).unwrap();
    for args in [
        "blocksize,512,search,7",
        "blocksize,512,search,25",
        "geometry,N,4096,search,status=ext2_on,4",
        "geometry,H,1,S,8,C,1,search",
        "geometry,H,255,S,2147483647,C,2147483647,N,4096,search",
        "blocksize,512,search,18446744073709551615",
    ] {
        let script = format!("partition_i386,1,{args}");
        let err = photorec_cmd::parse(&script)
            .unwrap()
            .resolve(&image, 512, &Cancel::default())
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "{script}");
    }
    fs::write(&image, ext_cmd::volume()).unwrap();
    let cmd =
        photorec_cmd::parse("partition_none,geometry,H,1,S,512,C,1,ext2_group,0,search").unwrap();
    assert!(cmd.resolve(&image, 512, &Cancel::default()).is_err());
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
    let alias = run(&["-d", "alias", "/cmd", "source.img", script]);
    assert!(
        alias.status.success(),
        "{}",
        String::from_utf8_lossy(&alias.stderr)
    );
    assert_eq!(
        fs::read(
            dir.path()
                .join("alias")
                .join(event["data"]["filename"].as_str().unwrap())
        )
        .unwrap(),
        image[4096..4165]
    );
    for bad in [
        "partition_none,advanced,list",
        "partition_gpt,4,search",
        "partition_none,1,search",
        "partition_none,fileopt,everything,disable,search",
        "partition_none,search,write",
        "partition_none,geometry,H,256,search",
        "partition_none,blocksize,512,search,272",
        "partition_none,options,lowmem,paranoid_none,search",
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

#[cfg(feature = "cli")]
#[test]
fn cli_lowmem_caps_native_scan_buffers_and_retains_output_limits() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("source.img"), grid_fixture()).unwrap();
    let run = |dst: &str, lowmem: bool, extra: &[&str]| {
        let mode = if lowmem { "options,lowmem," } else { "" };
        let script = format!(
            "partition_none,fileopt,everything,disable,bmp,enable,{mode}blocksize,512,search"
        );
        Command::new(env!("CARGO_BIN_EXE_rescue"))
            .current_dir(root)
            .args([
                "--quiet",
                "recover",
                "source.img",
                "-o",
                dst,
                "--photorec-cmd",
                &script,
            ])
            .args(extra)
            .output()
            .unwrap()
    };
    // With 32 workers these chunks would exceed the ordinary 256 MiB limit.
    let large = ["--chunk-size", "16777216", "--threads", "32"];
    assert!(!run("oversize", false, &large).status.success());
    assert!(!root.join("oversize").exists());
    let capped = run("capped", true, &large);
    assert!(
        capped.status.success(),
        "{}",
        String::from_utf8_lossy(&capped.stderr)
    );
    assert_eq!(
        fs::read_to_string(root.join("capped/manifest.jsonl"))
            .unwrap()
            .lines()
            .count(),
        8
    );
    for bad in [
        ["--threads", "33"],
        ["--threads", "0"],
        ["--chunk-size", "0"],
    ] {
        assert!(!run("invalid", true, &bad).status.success());
        assert!(!root.join("invalid").exists());
    }
    assert!(!run("limited", true, &["--max-files", "1"]).status.success());
    assert_eq!(
        fs::read_to_string(root.join("limited/manifest.jsonl"))
            .unwrap()
            .lines()
            .count(),
        1
    );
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
    for (options, count, recover) in [
        ("options,mode_ext2,blocksize,1024,search", 1, true),
        ("ext2_group,1,search", 2, true),
        ("ext2_inode,17,search", 3, true),
        ("blocksize,1024,search,status=ext2_on", 1, true),
        (
            "options,mode_ext2,blocksize,1024,search,status=ext2_off",
            1,
            false,
        ),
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
        let script = format!("partition_none,fileopt,everything,disable,png,enable,{options}");
        let expected = if recover {
            vec![png.as_slice()]
        } else {
            vec![]
        };
        compare_files(&bytes, &script, expected, reference);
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

// Each entry occupies an 8 KiB slot. The expected count includes the byte
// triggering DC_STOP. Zero means DC_ERROR or an invalid header. A whole slot
// means the next recognized header terminated this candidate.
fn compare_paranoid_no(reference: bool) {
    const SLOT: usize = 8192;
    let png = &fixture()[4096..4165];
    let mut cases: Vec<(Vec<u8>, usize)> = vec![(ext_cmd::bmp().into(), 198), (png.into(), 65)];
    let mut bad = png.to_vec();
    bad[68] ^= 1;
    cases.push((bad, 65));
    let mut bad = png.to_vec();
    bad[16..20].fill(0);
    cases.push((bad, 0));
    let mut long = png[..33].to_vec();
    long.extend(70000u32.to_be_bytes());
    long.extend(b"IDAT");
    cases.push((long, SLOT));
    let mut bad = png.to_vec();
    bad[39] = b'!';
    cases.push((bad, 0));
    for (magic, end) in [(b"\x8bJNG", b"IEND"), (b"\x8aMNG", b"MEND")] {
        let mut alt = png.to_vec();
        alt[..4].copy_from_slice(magic);
        alt[61..65].copy_from_slice(end);
        cases.push((alt, 65));
    }
    let mut gif = b"GIF89a\0\0\0\0\0\0\0!\xf9\x04\x01\0\0\0\0;".to_vec();
    cases.push((gif.clone(), gif.len() + 1));
    *gif.last_mut().unwrap() = 127;
    cases.push((gif, 0));
    let jpg = b"\xff\xd8\xff\xe0\0\x10JFIF\0\x01\x01\0\0\x01\0\x01\0\0\xff\xc0\0\x0b\x08\0\x01\0\x01\x01\x01\x11\0\xff\xda\0\x08\x01\x01\0\0?\0?\xff\xd9";
    cases.push((jpg.to_vec(), jpg.len()));
    cases.push((b"\xff\xd8\xff\xd9".to_vec(), 0));
    cases.push((jpg[..jpg.len() - 2].to_vec(), SLOT));
    cases.push((b"%PDF-1.7\n%%EOF\n".to_vec(), SLOT));
    cases.push((
        b"%PDF-1.7\n1 0 obj <</Linearized 1 /L 1500 >>\n%%EOF\n".to_vec(),
        1500,
    ));
    let mut archive = b"7z\xbc\xaf\x27\x1c".to_vec();
    archive.resize(12, 0);
    archive.extend(300u64.to_le_bytes().repeat(2));
    cases.push((archive, 632));
    let mut sql = b"SQLite format 3\0\x02".to_vec();
    sql.resize(28, 0);
    sql.extend(3u32.to_be_bytes());
    cases.push((sql, 1536));
    cases.push((b"RIFF\xfd\x01\0\0WAVE".to_vec(), 517));
    let mut ogg = b"OggS\0\x02".to_vec();
    ogg.resize(26, 0);
    ogg.extend([1, 202]);
    cases.push((ogg.clone(), 230 + 283));
    // PhotoRec also accepts a standalone page without Beginning Of Stream.
    // A preceding non-Ogg file ensures this is a separate candidate.
    cases.push((png.into(), 65));
    ogg[5] = 0;
    cases.push((ogg, 230 + 283));
    let mut zip = b"PK\x03\x04\x14".to_vec();
    zip.resize(26, 0);
    zip.extend(b"\x01\0\0\0x");
    cases.push((zip, SLOT));
    cases.push((b"PK00PK\x03\x04".to_vec(), SLOT));
    cases.push((b"FDS\x1a\x01".to_vec(), SLOT));
    cases.push((b"NES\x1a".to_vec(), 16));
    cases.push((b"Kaydara FBX Binary  ".to_vec(), SLOT));
    cases.push((b"Compucon EOS Design File".to_vec(), SLOT));
    cases.push((png.into(), 65));
    let mut image = vec![0; SLOT * (cases.len() + 1) + 65536];
    for (slot, (bytes, _)) in image[SLOT..].chunks_mut(SLOT).zip(&cases) {
        slot[..bytes.len()].copy_from_slice(bytes);
    }
    for block in [512, 1024, 4096] {
        let mut expected = image[SLOT..]
            .chunks(SLOT)
            .zip(&cases)
            .filter(|(_, (_, n))| *n != 0)
            .map(|(slot, (_, n))| &slot[..n.next_multiple_of(block)])
            .collect::<Vec<_>>();
        expected.sort();
        let script = format!(
            "partition_none,fileopt,everything,disable,bmp,enable,png,enable,jpg,enable,gif,enable,zip,enable,pdf,enable,7z,enable,riff,enable,sqlite,enable,ogg,enable,fds,enable,nes,enable,fbx,enable,che,enable,options,paranoid_bf,paranoid_no,blocksize,{block},wholespace,search"
        );
        compare_files(&image, &script, expected, reference);
    }
    let simple = fixture();
    let script = "partition_none,fileopt,everything,disable,png,enable,bmp,enable,options,paranoid_no,paranoid,blocksize,512,search";
    compare_files(
        &simple,
        script,
        vec![&simple[8192..8390], &simple[4096..4165]],
        reference,
    );
}

#[test]
fn paranoid_no_retains_block_data_and_rejects_stream_errors() {
    compare_paranoid_no(false);
}

#[test]
#[ignore = "requires a trusted pinned PhotoRec build in REFERENCE_BIN"]
fn compare_photorec_paranoid_no() {
    compare_paranoid_no(true);
}

#[test]
fn paranoid_no_preserves_caps_identification_and_replay_settings() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("source");
    let prior = dir.path().join("prior");
    let saved = dir.path().join("saved");
    let mut bytes = fixture();
    bytes[4164] ^= 1;
    fs::write(&src, &bytes[4096..])?;
    let cancel = Cancel::default();
    let mut opts = photorec_cmd::parse("partition_none,fileopt,everything,disable,png,enable,bmp,enable,options,paranoid_no,search")?
        .resolve(&src,1024,&cancel)?;
    assert_eq!(opts.alignment, Some(1024));
    opts.chunk_size = 537;
    opts.threads = 3;
    assert_eq!(rescue::identify(&src, &opts, &cancel)?, None);
    opts.paranoid_no = false;
    assert_eq!(run(&src, None, &opts, &cancel, |_| {})?.files, 1);
    opts.paranoid_no = true;
    opts.max_file_size = 80;
    assert_eq!(run(&src, None, &opts, &cancel, |_| {})?.bytes, 160);
    opts.max_file_size = 4096;
    opts.max_output_bytes = 2047;
    let err = run(&src, Some(&prior), &opts, &cancel, |_| {}).unwrap_err();
    assert!(err.to_string().contains("max_output_bytes"));
    assert_eq!(rescue::verify(&prior)?.checked, 1);
    opts.max_output_bytes = 2048;
    opts.max_files = 1;
    let err = run(&src, None, &opts, &cancel, |_| {}).unwrap_err();
    assert!(err.to_string().contains("max_files"));
    opts.max_files = 2;
    let resume = |opts: &rescue::Options| {
        rescue::resume_targeted(&src, &prior, &saved, opts, &[], &[], &cancel, |_| {})
    };
    opts.paranoid_no = false;
    assert!(
        resume(&opts)
            .unwrap_err()
            .to_string()
            .contains("settings differ")
    );
    assert!(!saved.exists());
    opts.paranoid_no = true;
    assert_eq!(resume(&opts)?.bytes, 2048);
    assert!(rescue::verify(&saved)?.ok());
    assert_eq!(fs::read(src)?, &bytes[4096..]);
    Ok(())
}

fn compare_pass_starts(reference: bool) {
    let mut image = grid_fixture();
    for (pass, begin, length) in [
        ("find_offset", 0, 198),
        ("find_offset,16", 16, 198),
        ("ext2_on_save_everything", 0, 512),
        ("ext2_off_save_everything,16", 16, 512),
    ] {
        let script = format!(
            "partition_none,fileopt,everything,disable,bmp,enable,blocksize,512,wholespace,search,status={pass}"
        );
        let expected = [1, 8, 9, 16, 24, 512, 513, 1024]
            .into_iter()
            .filter(|&n| n >= begin)
            .map(|n| &image[n * 512..n * 512 + length])
            .collect();
        compare_files(&image, &script, expected, reference);
    }

    // The first bitmap is not on a run boundary. Adding a bitmap at the
    // beginning lets the direct BF pass visit the adjacent one, then stop.
    for first in [false, true] {
        if first {
            image[..512].fill(0);
            image[..198].copy_from_slice(&ext_cmd::bmp());
        }
        for mode in ["on", "off"] {
            let script = format!(
                "partition_none,fileopt,everything,disable,bmp,enable,blocksize,512,wholespace,search,status=ext2_{mode}_bf"
            );
            let expected = if first {
                vec![&image[512..710], &image[..198]]
            } else {
                vec![]
            };
            compare_files(&image, &script, expected, reference);
        }
    }
}

#[test]
fn explicit_passes_use_remainder_starts_and_whole_block_estimates() {
    compare_pass_starts(false);
}

#[test]
#[ignore = "requires pinned PhotoRec"]
fn compare_photorec_pass_starts() {
    compare_pass_starts(true);
}

fn discover_offsets(reference: bool) {
    let cases: &[(&[usize], u32, u64)] = &[
        (&[1, 9, 17, 25, 33, 41, 49, 57, 65, 73, 78], 4096, 512),
        (&[8, 16, 24], 4096, 0),
        (&[3], 32768, 1536),
        (&[0, 64], 32768, 0),
        (&[1, 2, 3], 512, 0),
        (&[0, 8, 16], 4096, 0),
        (&[65, 129], 32768, 512),
    ];
    let script =
        "partition_none,fileopt,everything,disable,bmp,enable,wholespace,search,status=find_offset";
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("image");
    for &(starts, unit, phase) in cases {
        let mut bytes = vec![0; 1 << 20];
        for (index, &sector) in starts.iter().enumerate() {
            let start = sector * 512;
            bytes[start..start + 198].copy_from_slice(&ext_cmd::bmp());
            bytes[start + 197] = index as u8;
        }
        fs::write(&path, &bytes).unwrap();
        let cmd = photorec_cmd::parse(script)
            .unwrap()
            .with_scan_buffers(2, 2049)
            .unwrap();
        let opts = cmd.resolve(&path, 512, &Cancel::default()).unwrap();
        assert_eq!(
            (opts.alignment, opts.offset, opts.length),
            (Some(unit), phase, Some(bytes.len() as u64 - phase))
        );
        let expected = starts
            .iter()
            .take(10)
            .map(|n| &bytes[n * 512..n * 512 + 198])
            .collect();
        compare_files(&bytes, script, expected, reference);
        if reference {
            let output = Command::new(
                std::path::PathBuf::from(std::env::var_os("REFERENCE_BIN").unwrap())
                    .join("photorec")
                    .canonicalize()
                    .unwrap(),
            )
            .current_dir(dir.path())
            .env("HOME", dir.path())
            .args(["/log", "/debug", "/d", "probe", "/cmd", "image", script])
            .output()
            .unwrap();
            assert!(output.status.success());
            let log = fs::read(dir.path().join("photorec.log")).unwrap();
            let line = format!("blocksize={unit}, offset={phase}");
            assert!(
                String::from_utf8_lossy(&log)
                    .lines()
                    .any(|s| s.trim() == line)
            );
        }
    }
}

#[test]
fn discovery_uses_ten_starts_and_preserves_their_grid_phase() {
    discover_offsets(false);
}

#[test]
#[ignore = "requires pinned PhotoRec"]
fn compare_photorec_discovery_offsets() {
    discover_offsets(true);
}
