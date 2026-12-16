//! Restart tests run through the same public API as the CLI.
use rescue::{Cancel, Event, Finding, Options, Stats, resume_targeted, run, verify};
use std::{fs, io, path::Path};

const AU: &[u8] = b".snd\0\0\0\x18\0\0\0\x04\0\0\0\x02\0\0\x1f\x40\0\0\0\x01abcd";
const FIRST: &str = "f0000000000000000.au";

fn options() -> Options {
    Options {
        formats: vec!["au".into()],
        ..Options::default()
    }
}

fn stop_after_one(path: &Path, out: &Path, opts: &Options) -> io::Result<()> {
    let cancel = Cancel::default();
    let stats = run(path, Some(out), opts, &cancel, |e| {
        if matches!(e, Event::Found(_)) {
            cancel.cancel();
        }
    })?;
    assert!(stats.cancelled);
    assert_eq!(stats.files, 1);
    Ok(())
}

fn resume(image: &Path, previous: &Path, out: &Path, opts: &Options) -> io::Result<Stats> {
    resume_targeted(
        image,
        previous,
        out,
        opts,
        &[],
        &[],
        &Cancel::default(),
        |_| {},
    )
}

#[test]
fn deferred_estimates_replay_even_if_progress_already_reached_the_end() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let image = tmp.path().join("secret-image-name");
    let rules = tmp.path().join("custom.sig");
    fs::write(&rules, "mine 0 \"CUSTOM\"\n")?;
    fs::write(&image, b"....CUSTOM1234CUSTOM56CUSTOM")?;
    let opts = Options {
        signature_file: Some(rules.clone()),
        formats: vec!["mine".into()],
        offset: 4,
        ..Options::default()
    };
    let old = tmp.path().join("old");
    let out = tmp.path().join("out");
    let reference = tmp.path().join("reference");
    stop_after_one(&image, &old, &opts)?;
    let stats: Stats = serde_json::from_slice(&fs::read(old.join("summary.json"))?)?;
    assert_eq!(stats.scanned, stats.total);
    let descriptor = fs::read_to_string(old.join("resume.json"))?;
    assert!(!descriptor.contains("secret-image-name") && !descriptor.contains("custom.sig"));
    let prefix = fs::read(old.join("manifest.jsonl"))?;
    run(&image, Some(&reference), &opts, &Cancel::default(), |_| {})?;
    fs::write(&rules, "mine 0 \"CHANGED\"\n")?;
    assert!(resume(&image, &old, &out, &opts).is_err());
    assert!(!out.exists());
    fs::write(&rules, "mine 0 \"CUSTOM\"\n")?;
    let opts = Options {
        threads: 3,
        chunk_size: 2,
        ..opts
    };
    let stats = resume(&image, &old, &out, &opts)?;
    assert_eq!((stats.files, stats.candidates, stats.bytes), (3, 3, 24));
    assert!(verify(&out)?.ok());
    assert!(!verify(&old)?.completed);
    assert_eq!(fs::read(old.join("manifest.jsonl"))?, prefix);
    assert_eq!(
        fs::read(out.join("manifest.jsonl"))?,
        fs::read(reference.join("manifest.jsonl"))?
    );
    assert!(resume(&image, &out, &tmp.path().join("finished"), &opts).is_err());
    Ok(())
}

#[test]
fn quotas_apply_to_the_combined_output_and_cancellation_is_restartable() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let image = tmp.path().join("image");
    fs::write(&image, AU.repeat(3))?;
    let old = tmp.path().join("old");
    let limit = Options {
        max_files: 1,
        ..options()
    };
    assert!(run(&image, Some(&old), &limit, &Cancel::default(), |_| {}).is_err());
    assert!(!old.join("summary.json").exists());
    let retry = tmp.path().join("retry");
    let bytes = Options {
        max_output_bytes: AU.len() as u64,
        ..options()
    };
    let error = resume(&image, &old, &retry, &bytes).unwrap_err();
    assert!(error.to_string().contains("max_output_bytes"));
    assert_eq!(verify(&retry)?.checked, 1);

    let cancelled = tmp.path().join("cancelled");
    let cancel = Cancel::default();
    let mut events = Vec::new();
    let stats = resume_targeted(
        &image,
        &retry,
        &cancelled,
        &options(),
        &[],
        &[],
        &cancel,
        |event| {
            if let Event::Found(f) = event {
                events.push(f.offset);
                if events.len() == 2 {
                    cancel.cancel();
                }
            }
        },
    )?;
    assert!(stats.cancelled);
    assert_eq!(events, [0, 28]);
    let out = tmp.path().join("out");
    let stats = resume(&image, &cancelled, &out, &options())?;
    assert_eq!((stats.files, stats.bytes), (3, 84));
    assert!(verify(&out)?.ok());
    fs::write(old.join(FIRST), b"damaged")?;
    assert_eq!(fs::read(out.join(FIRST))?, AU);
    assert_eq!(fs::read(retry.join(FIRST))?, AU);
    Ok(())
}

#[test]
fn reject_changed_source_options_existing_and_nested_destinations() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let image = tmp.path().join("image");
    let old = tmp.path().join("old");
    let out = tmp.path().join("out");
    fs::write(&image, AU.repeat(3))?;
    stop_after_one(&image, &old, &options())?;
    assert!(resume(&image, &old, &old.join("nested"), &options()).is_err());
    assert!(!old.join("nested").exists());
    assert!(resume(&image, &old, &old, &options()).is_err());
    for opts in [
        Options {
            offset: 1,
            ..options()
        },
        Options {
            photorec_compat: true,
            ..options()
        },
        Options {
            tar_blocking_factor: Some(20),
            ..options()
        },
        Options {
            mode_ext2: true,
            ..options()
        },
        Options {
            embedded: true,
            ..options()
        },
        Options {
            max_file_size: 99,
            ..options()
        },
        Options {
            formats: vec![],
            ..options()
        },
    ] {
        assert!(resume(&image, &old, &out, &opts).is_err());
        assert!(!out.exists());
    }
    // Force a changed modification time even with a coarse filesystem clock.
    fs::File::options()
        .write(true)
        .open(&image)?
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000))?;
    assert!(resume(&image, &old, &out, &options()).is_err());
    assert!(!out.exists());
    assert_eq!(fs::read(old.join(FIRST))?, AU);
    Ok(())
}

#[test]
fn damaged_files_forged_hashes_and_torn_rows_never_publish() -> io::Result<()> {
    use sha2::{Digest, Sha256};
    let tmp = tempfile::tempdir()?;
    let image = tmp.path().join("image");
    fs::write(&image, AU.repeat(2))?;
    for case in 0..8 {
        let old = tmp.path().join(format!("old{case}"));
        let out = tmp.path().join(format!("out{case}"));
        stop_after_one(&image, &old, &options())?;
        let manifest = old.join("manifest.jsonl");
        let line = fs::read(&manifest)?;
        let mut row: Finding = serde_json::from_slice(&line)?;
        match case {
            0 => {
                let bytes = [0u8; AU.len()];
                fs::write(old.join(FIRST), bytes)?;
                row.sha256 = Some(format!("{:x}", Sha256::digest(bytes)));
                fs::write(&manifest, format!("{}\n", serde_json::to_string(&row)?))?;
            }
            1 => {
                row.filename = Some("../image".into());
                fs::write(&manifest, format!("{}\n", serde_json::to_string(&row)?))?;
            }
            2 => fs::write(&manifest, &line[..line.len() - 1])?,
            3 => fs::write(&manifest, line.repeat(2))?,
            4 => fs::write(old.join("unexpected"), AU)?,
            5 => fs::write(old.join("resume.json"), b"{}")?,
            6 => fs::write(old.join(FIRST), b"truncated")?,
            _ => {
                let path = old.join("summary.json");
                let mut summary: Stats = serde_json::from_slice(&fs::read(&path)?)?;
                summary.rejected = u64::MAX;
                fs::write(path, serde_json::to_vec(&summary)?)?;
            }
        }
        assert!(
            resume(&image, &old, &out, &options()).is_err(),
            "case {case}"
        );
        assert!(!out.join("summary.json").exists());
        assert!(!out.join(FIRST).exists(), "case {case}");
        assert_eq!(fs::read(&image)?, AU.repeat(2));
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn reject_links_to_identical_files() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let image = tmp.path().join("image");
    fs::write(&image, AU.repeat(2))?;
    for (i, name) in ["manifest.jsonl", "summary.json", "resume.json", FIRST]
        .iter()
        .enumerate()
    {
        let old = tmp.path().join(format!("old{i}"));
        let out = tmp.path().join(format!("out{i}"));
        stop_after_one(&image, &old, &options())?;
        let real = tmp.path().join(name);
        fs::rename(old.join(name), &real)?;
        std::os::unix::fs::symlink(&real, old.join(name))?;
        assert!(resume(&image, &old, &out, &options()).is_err());
        assert!(!out.join(FIRST).exists());
    }
    Ok(())
}

#[test]
fn an_active_run_cannot_be_used_as_a_saved_prefix() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let image = tmp.path().join("image");
    fs::write(&image, AU.repeat(2))?;
    let old = tmp.path().join("old");
    let out = tmp.path().join("out");
    let cancel = Cancel::default();
    let stats = run(&image, Some(&old), &options(), &cancel, |e| {
        if matches!(e, Event::Found(_)) {
            assert!(resume(&image, &old, &out, &options()).is_err());
            assert!(!out.exists());
            cancel.cancel();
        }
    })?;
    assert!(stats.cancelled);
    assert_eq!(resume(&image, &old, &out, &options())?.files, 2);
    Ok(())
}

#[test]
fn model_content_is_pinned_before_any_file_is_committed() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let image = tmp.path().join("image");
    let model = tmp.path().join("model");
    let samples = tmp.path().join("samples");
    fs::write(&image, AU.repeat(2))?;
    for label in ["alpha", "beta"] {
        fs::create_dir_all(samples.join(label))?;
        fs::write(samples.join(label).join("sample"), label)?;
    }
    rescue::ai::train(&samples, &model)?;
    let opts = Options {
        ai_model: Some(model.clone()),
        ..options()
    };
    let old = tmp.path().join("old");
    let out = tmp.path().join("out");
    let cancel = Cancel::default();
    cancel.cancel();
    let stats = run(&image, Some(&old), &opts, &cancel, |_| {})?;
    assert!(stats.cancelled && stats.files == 0);
    let original = fs::read_to_string(&model)?;
    fs::write(&model, original.replace("alpha", "relabelled"))?;
    assert!(resume(&image, &old, &out, &opts).is_err());
    assert!(!out.exists());
    fs::write(&model, original)?;
    assert_eq!(resume(&image, &old, &out, &opts)?.files, 2);
    assert!(verify(&out)?.ok());
    Ok(())
}

#[cfg(unix)]
#[test]
fn replay_and_new_files_share_the_pinned_source_when_renamed() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let image = tmp.path().join("image");
    let renamed = tmp.path().join("original");
    let old = tmp.path().join("old");
    let out = tmp.path().join("out");
    fs::write(&image, AU.repeat(3))?;
    stop_after_one(&image, &old, &options())?;
    let stats = resume_targeted(
        &image,
        &old,
        &out,
        &options(),
        &[],
        &[],
        &Cancel::default(),
        |event| {
            if let Event::Progress(s) = event
                && s.scanned == 0
                && !renamed.exists()
            {
                fs::rename(&image, &renamed).unwrap();
                fs::write(&image, [0u8; 84]).unwrap();
            }
        },
    )?;
    assert!(renamed.exists());
    assert_eq!(stats.files, 3);
    assert_eq!(fs::read(out.join("f0000000000000038.au"))?, AU);
    assert!(verify(&out)?.ok());
    Ok(())
}
