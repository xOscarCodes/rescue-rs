use rescue::{Cancel, Event, Options, photorec_session::run, verify};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

#[allow(dead_code)]
#[path = "common/ext_cmd.rs"]
mod ext_cmd;

const SETTINGS: &str = "partition_none,255,blocksize,512,fileopt,everything,disable,bmp,enable,\
                        options,paranoid,keep_corrupted_file_no,wholespace,search,status=";

// The two photorec.ses files written by 1656893508ab347212b9694e3fef40e6c26c3be4
// before and after SIGINT. Keep the original SHA-256s to check the serialization.
fn captured(stopped: bool) -> Vec<u8> {
    let (stamp, tail, digest) = if stopped {
        (
            1797415892,
            "ext2_off,2795,inter\n0-0\n2-3\n5-5\n7-999\n1001-131071\n",
            "9ee5eb0ceccb3ec7019c4d699d891adbee569b65107aac424ef6be071edcd078",
        )
    } else {
        (
            1797415891,
            "find_offset,inter\n0-131071\n",
            "633866ad35f9cb023ea05d28f708aaceb09354365fb9923e4f924ac66345a05c",
        )
    };
    let mut data = format!("#{stamp}\nmy fixture.img {SETTINGS}{tail}").into_bytes();
    data.resize(data.len() + 40960, 0);
    assert_eq!(format!("{:x}", Sha256::digest(&data)), digest);
    data
}

fn bitmap_image(path: &Path, size: u64, sectors: &[u64]) -> io::Result<()> {
    let mut file = File::create_new(path)?;
    file.set_len(size)?;
    for &lba in sectors {
        file.seek(SeekFrom::Start(lba * 512))?;
        file.write_all(&ext_cmd::bmp())?;
    }
    Ok(())
}

fn replay(reference: bool) -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path();
    let image = dir.join("caller selected.img");
    let sectors = [1, 4, 6, 1000, 5000, 100000, 131067];
    bitmap_image(&image, 64 << 20, &sectors)?;
    for stopped in [true, false] {
        let session = dir.join("import.ses");
        let bytes = captured(stopped);
        fs::write(&session, &bytes)?;
        let output = dir.join(if stopped { "stopped" } else { "first" });
        let mut found = vec![];
        let stats = run(
            &image,
            &session,
            512,
            Some(&output),
            &Options::default(),
            &Cancel::default(),
            |event| {
                if let Event::Found(f) = event {
                    found.push((f.offset, output.join(f.filename.unwrap())));
                }
            },
        )?;
        let expected = if stopped { &sectors[4..] } else { &sectors[..] };
        assert_eq!(
            stats.skipped_unselected,
            if stopped { 2795 * 512 } else { 0 }
        );
        assert_eq!((stats.total, stats.scanned), (64 << 20, 64 << 20));
        assert_eq!(found.len(), expected.len());
        assert!(verify(&output)?.ok());
        assert_eq!(fs::read(&session)?, bytes);
        assert!(!dir.join("my fixture.img").exists());
        let original = dir.join("my fixture.img");
        let prefix = if stopped { "c-stop" } else { "c-first" };
        if reference {
            // Only give the native tool disposable fixture copies. Its
            // 'resume' command consumes photorec.ses in the working directory.
            fs::copy(&image, &original)?;
            fs::write(dir.join("photorec.ses"), bytes)?;
            let exe = PathBuf::from(std::env::var_os("REFERENCE_BIN").unwrap())
                .join("photorec")
                .canonicalize()?;
            let status = std::process::Command::new(exe)
                .current_dir(dir)
                .env("HOME", dir)
                .args(["/d", prefix, "/cmd", "my fixture.img", "resume"])
                .status()?;
            assert!(status.success());
            fs::remove_file(&original)?;
            let count = fs::read_dir(dir.join(format!("{prefix}.1")))?
                .filter_map(Result::ok)
                .filter(|f| f.path().extension().is_some_and(|s| s == "bmp"))
                .count();
            assert_eq!(count, found.len());
        }
        for (&lba, (offset, file)) in expected.iter().zip(found) {
            assert_eq!(offset, lba * 512);
            assert_eq!(fs::read(&file)?, ext_cmd::bmp());
            if reference {
                let path = dir.join(format!("{prefix}.1/f{lba:07}.bmp"));
                assert_eq!(fs::read(file)?, fs::read(path)?);
            }
        }
    }
    Ok(())
}

#[test]
fn pinned_sessions_recover_only_the_remaining_bitmaps() -> io::Result<()> {
    replay(false)
}

#[test]
#[ignore = "requires a trusted noninteractive pinned PhotoRec build in REFERENCE_BIN"]
fn compare_with_photorec_resume() -> io::Result<()> {
    replay(true)
}

fn saved(dir: &Path, tail: &str) -> io::Result<PathBuf> {
    let path = dir.join("selected.ses");
    fs::write(&path, format!("#1\nignored path.img {SETTINGS}{tail}"))?;
    Ok(path)
}

#[test]
fn cursor_and_shifted_run_grids_obey_independent_sector_and_block_units() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let image = dir.join("image");
    bitmap_image(
        &image,
        18 * 1024,
        &[0, 4, 6, 8, 10, 14, 16, 20, 22, 24, 26, 34],
    )?;
    let session = saved(dir, "ext2_on,3,inter\n0-0\n2-8\n10-17\n")?;
    let data = fs::read_to_string(&session)?
        .replace("blocksize,512", "blocksize,2048")
        .replace("wholespace", "expert,lowmem,wholespace")
        .replace('\n', "\r\n")
        .replace("ignored path.img", "/missing/ignored path.img");
    let mut data = data.into_bytes();
    data[5] = 0xff; // Arbitrary native path bytes are opaque.
    fs::write(&session, &data)?;
    let mut offsets = vec![];
    let policy = Options {
        chunk_size: 513,
        ..Options::default()
    };
    let stats = run(
        &image,
        &session,
        1024,
        None,
        &policy,
        &Cancel::default(),
        |e| {
            if let Event::Found(f) = e {
                assert!(f.filename.is_none());
                offsets.push(f.offset / 512);
            }
        },
    )?;
    assert_eq!(offsets, [6, 10, 14, 20, 24]);
    assert_eq!(stats.skipped_unselected, 4 * 1024);
    assert_eq!(stats.fragment_block_size, 2048);
    assert_eq!(fs::read(&session)?, data);
    Ok(())
}

#[test]
fn sparse_selection_intersects_current_fat_allocation_in_partition() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let image = dir.join("image");
    let mut bytes = vec![0; 24 * 512];
    bytes[450] = 1;
    bytes[454] = 8;
    bytes[458] = 12;
    bytes[510..512].copy_from_slice(&[0x55, 0xaa]);
    let fat = &mut bytes[8 * 512..];
    fat[11..24].copy_from_slice(&[0, 2, 1, 1, 0, 1, 16, 0, 12, 0, 0xf8, 1, 0]);
    fat[510..512].copy_from_slice(&[0x55, 0xaa]);
    // The filesystem allocates sectors 11 and 13. Session ranges also
    // exclude sectors 14 and 15 and start at the absolute cursor 11.
    fat[512..520].copy_from_slice(&[0xf8, 255, 255, 255, 15, 0, 255, 15]);
    for lba in 11..=20 {
        bytes[lba * 512..lba * 512 + 198].copy_from_slice(&ext_cmd::bmp());
    }
    fs::write(&image, &bytes)?;
    let session = saved(dir, "ext2_off,11,inter\n8-13\n16-19\n")?;
    let text = fs::read_to_string(&session)?
        .replace("partition_none,255", "partition_i386,1")
        .replace("wholespace", "freespace");
    fs::write(&session, &text)?;
    let mut offsets = vec![];
    let stats = run(
        &image,
        &session,
        512,
        None,
        &Options::default(),
        &Cancel::default(),
        |e| {
            if let Event::Found(f) = e {
                offsets.push(f.offset / 512);
            }
        },
    )?;
    assert_eq!(offsets, [12, 16, 17, 18, 19]);
    assert_eq!((stats.range_offset, stats.total), (8 * 512, 12 * 512));
    assert_eq!(stats.skipped_unselected, 5 * 512);
    assert_eq!(stats.skipped_allocated, 2 * 512);
    assert_eq!(fs::read(&image)?, bytes);
    for bad in [
        text.replace("16-19", "16-20"),
        text.replace("8-13", "7-13"),
        text.replace("i386,1", "i386,2"),
    ] {
        fs::write(&session, bad)?;
        assert!(
            run(
                &image,
                &session,
                512,
                None,
                &Options::default(),
                &Cancel::default(),
                |_| {}
            )
            .is_err()
        );
    }
    Ok(())
}

#[test]
fn custom_hits_and_truncated_files_cannot_spill_across_gaps_or_eof() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let image = dir.join("image");
    let mut data = vec![0; 5 * 512 + 35];
    for lba in [0, 2, 3, 5] {
        data[lba * 512..lba * 512 + 7].copy_from_slice(b"ALPHAXY");
    }
    let mut bitmap = ext_cmd::bmp();
    bitmap[2..6].copy_from_slice(&640u32.to_le_bytes());
    data[512..512 + 198].copy_from_slice(&bitmap);
    fs::write(&image, &data)?;
    let session = saved(dir, "ext2_off_save_everything,inter\n0-1\n3-3\n5-5\n")?;
    let text = fs::read_to_string(&session)?.replace("bmp,enable", "bmp,enable,custom,enable");
    fs::write(&session, &text)?;
    let sig = dir.join("photorec.sig");
    fs::write(&sig, "xnote 0 \"ALPHAXY\"\n")?;
    let output = dir.join("out");
    assert!(
        run(
            &image,
            &session,
            512,
            Some(&output),
            &Options::default(),
            &Cancel::default(),
            |_| {}
        )
        .is_err()
    );
    assert!(!output.exists());
    let policy = Options {
        signature_file: Some(sig),
        chunk_size: 73,
        ..Options::default()
    };
    let mut results = vec![];
    let stats = run(
        &image,
        &session,
        512,
        Some(&output),
        &policy,
        &Cancel::default(),
        |e| {
            if let Event::Found(f) = e {
                let bytes = fs::read(output.join(f.filename.unwrap())).unwrap();
                assert_eq!(
                    bytes,
                    &data[f.offset as usize..(f.offset + f.size) as usize]
                );
                results.push((f.offset / 512, f.size, f.integrity));
            }
        },
    )?;
    use rescue::Integrity::Estimated;
    assert_eq!(
        results,
        [
            (0, 512, Estimated),
            // SAVE_EVERYTHING skips the final BMP check and keeps the last block.
            (1, 512, Estimated),
            (3, 512, Estimated),
            (5, 35, Estimated),
        ]
    );
    assert_eq!(stats.skipped_unselected, 1024);
    assert!(verify(&output)?.ok());
    assert_eq!(fs::read(&image)?, data);
    assert_eq!(fs::read_to_string(&session)?, text);
    Ok(())
}

#[test]
fn budgets_and_cancellation_span_all_runs_without_native_resume_confusion() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let image = dir.join("image");
    bitmap_image(&image, 4096, &[1, 2, 3, 5])?;
    let session = saved(dir, "ext2_off,inter\n1-1\n3-3\n5-5\n")?;
    for (expected, policy) in [
        (
            "max_files",
            Options {
                max_files: 1,
                ..Options::default()
            },
        ),
        (
            "max_output_bytes",
            Options {
                max_output_bytes: 395,
                ..Options::default()
            },
        ),
    ] {
        let out = dir.join(expected);
        let err = run(
            &image,
            &session,
            512,
            Some(&out),
            &policy,
            &Cancel::default(),
            |_| {},
        )
        .unwrap_err();
        assert!(err.to_string().contains(expected), "{err}");
        assert_eq!(
            fs::read_to_string(out.join("manifest.jsonl"))?
                .lines()
                .count(),
            1
        );
        assert!(!out.join("summary.json").exists());
    }
    let policy = Options {
        max_file_size: 197,
        ..Options::default()
    };
    let dry = run(
        &image,
        &session,
        512,
        None,
        &policy,
        &Cancel::default(),
        |_| {},
    )?;
    assert_eq!(dry.files, 0);

    let cancel = Cancel::default();
    let prior = dir.join("first");
    let policy = Options::default();
    let stopped = run(&image, &session, 512, Some(&prior), &policy, &cancel, |e| {
        if matches!(e, Event::Found(_)) {
            cancel.cancel();
        }
    })?;
    assert!(stopped.cancelled);
    assert_eq!(
        (stopped.files, stopped.scanned, stopped.skipped_unselected),
        (1, 1024, 512)
    );
    assert!(!verify(&prior)?.completed);
    let next = dir.join("next");
    assert!(run(&image, &session, 512, Some(&next), &policy, &cancel, |_| {}).is_err());
    let cancel = Cancel::default();
    let replay = rescue::photorec_cmd::parse(&format!("{SETTINGS}ext2_off"))?
        .resolve(&image, 512, &cancel)?;
    let err = rescue::resume_targeted(&image, &prior, &next, &replay, &[], &[], &cancel, |_| {})
        .unwrap_err();
    assert!(err.to_string().contains("settings differ"), "{err}");
    assert!(!next.exists());
    for existing in [&image, &session, &prior] {
        let err = run(
            &image,
            &session,
            512,
            Some(existing),
            &policy,
            &cancel,
            |_| {},
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    }
    let resumed = run(&image, &session, 512, Some(&next), &policy, &cancel, |_| {})?;
    assert_eq!(resumed.files, 3);
    assert!(verify(&next)?.ok());
    Ok(())
}

#[test]
fn default_registration_list_and_pass_flags() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let image = dir.join("image");
    bitmap_image(&image, 4096, &[1])?;
    for (pass, block) in [
        ("find_offset", 512),
        ("ext2_on", 512),
        ("ext2_off", 0),
        ("ext2_off_bf", 512),
        ("ext2_on_bf", 512),
        ("ext2_on_save_everything", 512),
    ] {
        let session = saved(dir, &format!("{pass},inter\n1-1\n"))?;
        let text = fs::read_to_string(&session)?
            .replace("blocksize,512,", "")
            .replace("everything,disable,bmp,enable,", "")
            .replace("wholespace", "mode_ext2,wholespace");
        fs::write(&session, &text)?;
        let stats = run(
            &image,
            &session,
            512,
            None,
            &Options::default(),
            &Cancel::default(),
            |_| {},
        )?;
        assert_eq!(stats.files, 1, "{pass}");
        assert_eq!(stats.fragment_block_size, block, "{pass}");
    }
    Ok(())
}

#[test]
fn malformed_or_unbounded_sessions_never_start_recovery() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let image = dir.join("image");
    bitmap_image(&image, 4096, &[1])?;
    let session = saved(dir, "ext2_off,2,inter\n1-3\n5-7\n")?;
    let original = fs::read_to_string(&session)?;
    let dst = dir.join("out");
    let reject = |path: &Path, sector, policy: &Options| {
        assert!(
            run(
                &image,
                path,
                sector,
                Some(&dst),
                policy,
                &Cancel::default(),
                |_| panic!()
            )
            .is_err()
        );
        assert!(!dst.exists());
    };
    let policy = Options::default();
    reject(dir, 512, &policy);
    reject(&session, 256, &policy);
    reject(&session, 0, &policy);
    reject(&session, 4096, &policy);
    reject(
        &session,
        512,
        &Options {
            offset: 1,
            ..policy.clone()
        },
    );
    reject(
        &session,
        512,
        &Options {
            threads: 0,
            ..policy.clone()
        },
    );
    #[cfg(unix)]
    {
        let link = dir.join("link");
        std::os::unix::fs::symlink(&session, &link)?;
        reject(&link, 512, &policy);
    }
    for (from, to) in [
        ("#1", "x1"),
        ("#1", "#"),
        ("#1", "#-1"),
        ("ignored path.img ", ""),
        ("partition_none,255", "partition_none"),
        ("blocksize,512", "geometry,N,4096"),
        ("blocksize,512", "blocksize,513"),
        ("blocksize,512", "ext2_group,0"),
        ("fileopt,", ""),
        ("bmp,enable", "unknown,enable"),
        ("bmp,enable", "custom,enable"),
        ("keep_corrupted_file_no", "exec"),
        ("wholespace", "freespace,wholespace"),
        ("ext2_off", "find_offset"),
        ("ext2_off", "unformatted"),
        ("ext2_off", "unknown"),
        (",inter", ""),
        (",inter", ",inter,search"),
        (",2,inter", ",+2,inter"),
        (",2,inter", ",4,inter"),
        (",2,inter", ",0,inter"),
        (",2,inter", ",8,inter"),
        (",2,inter", ",18446744073709551615,inter"),
        ("1-3\n5-7\n", ""),
        ("1-3", "1-0"),
        ("1-3", "-2"),
        ("5-7", "3-5"),
        ("5-7", "1-3"),
        ("5-7", "0-0"),
        ("5-7", "6-5"),
        ("5-7", "5-8"),
        ("5-7", "5-18446744073709551615"),
        ("5-7", "5-18446744073709551616"),
        ("5-7", "5-7-8"),
        ("5-7", "\n5-7"),
        ("5-7", "5-7\0"),
        ("5-7", "5-7\ntrailing"),
        ("5-7\n", "5-7"),
    ] {
        let bad = original.replace(from, to);
        assert_ne!(bad, original);
        fs::write(&session, bad)?;
        reject(&session, 512, &policy);
    }
    File::create(&session)?.set_len((16 << 20) + 1)?;
    reject(&session, 512, &policy);
    for bad in [vec![0; 40960], {
        let mut bytes = original.as_bytes().to_vec();
        bytes.resize(bytes.len() + 40960, 0);
        *bytes.last_mut().unwrap() = 1;
        bytes
    }] {
        fs::write(&session, bad)?;
        reject(&session, 512, &policy);
    }
    // The row limit counts the raw records, even when all are contiguous.
    let mut long = original.replace("1-3\n5-7\n", "");
    for i in 0..=262_144 {
        use std::fmt::Write;
        writeln!(long, "{i}-{i}").unwrap();
    }
    fs::write(&session, long)?;
    File::options()
        .write(true)
        .open(&image)?
        .set_len(262_145 * 512)?;
    reject(&session, 512, &policy);
    Ok(())
}

#[test]
fn fragment_search_stays_inside_each_saved_run() -> io::Result<()> {
    use flate2::{Compression, write::GzEncoder};

    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let image = dir.join("image");
    let mut state = 42u32;
    let noise = (0..9000)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect::<Vec<_>>();
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&noise)?;
    let stream = encoder.finish()?;
    let mut bytes = [&stream[..512], &[0; 1024], &stream[512..]].concat();
    bytes.resize(20 * 512, 0);
    fs::write(&image, bytes)?;
    for (ranges, count) in [("0-19\n", 1), ("0-0\n3-19\n", 0)] {
        let session = saved(dir, &format!("ext2_off_bf,inter\n{ranges}"))?;
        let text = fs::read_to_string(&session)?
            .replace("bmp,enable", "gz,enable")
            .replace("paranoid,", "paranoid_bf,");
        fs::write(&session, text)?;
        let stats = run(
            &image,
            &session,
            512,
            None,
            &Options::default(),
            &Cancel::default(),
            |_| {},
        )?;
        assert_eq!((stats.files, stats.fragmented), (count, count));
    }
    Ok(())
}

#[test]
fn brute_force_uses_the_original_search_space_boundaries() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let image = dir.join("image");
    bitmap_image(&image, 12 * 512, &[1, 4, 5, 7, 9])?;
    // Joinable addresses are still different discovery points. There is
    // no header at 0 or 8. Sector 5 becomes eligible after recovering 4.
    let session = saved(dir, "ext2_off_bf,inter\n0-3\n4-7\n8-8\n9-11\n")?;
    let mut positions = vec![];
    let stats = run(
        &image,
        &session,
        512,
        None,
        &Options::default(),
        &Cancel::default(),
        |e| {
            if let Event::Found(f) = e {
                positions.push(f.offset / 512);
            }
        },
    )?;
    assert_eq!(positions, [4, 5, 9]);
    assert_eq!(stats.scanned, stats.total);
    assert_eq!(stats.skipped_unselected, 0);
    Ok(())
}
