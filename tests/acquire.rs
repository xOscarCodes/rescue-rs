use rescue::{
    Cancel,
    acquire::{Options, acquire},
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
};

fn fixture() -> io::Result<(tempfile::TempDir, PathBuf, PathBuf, Vec<u8>)> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().canonicalize()?;
    // Physical acquisition treats even *.E01 as a regular file.
    let source = dir.join("source.E01");
    let bytes: Vec<_> = (0..(1024 * 1024 + 37)).map(|i| (i % 251) as u8).collect();
    fs::write(&source, &bytes)?;
    Ok((tmp, source, dir.join("out"), bytes))
}

fn resume() -> Options {
    Options {
        resume: true,
        ..Options::default()
    }
}

fn interrupt(source: &Path, dest: &Path) -> io::Result<()> {
    let cancel = Cancel::default();
    let result = acquire(source, dest, &Options::default(), &cancel, |done, total| {
        assert!(done > 0 && done < total);
        cancel.cancel();
    });
    assert_eq!(result.unwrap_err().kind(), ErrorKind::Interrupted);
    assert!(!dest.join("report.json").exists());
    Ok(())
}

#[test]
fn fresh_only_cancel_then_verify_and_resume() -> io::Result<()> {
    let (_tmp, source, dest, bytes) = fixture()?;
    let cancel = Cancel::default();
    assert!(acquire(&source, &dest, &resume(), &cancel, |_, _| {}).is_err());
    assert!(!dest.exists());
    interrupt(&source, &dest)?;
    let saved = fs::read(dest.join("image.dd"))?;
    assert_eq!(saved, bytes[..saved.len()]);
    assert!(acquire(&source, &dest, &Options::default(), &cancel, |_, _| {}).is_err());
    let mut seen = Vec::new();
    let result = acquire(&source, &dest, &resume(), &cancel, |n, total| {
        seen.push(n);
        assert_eq!(total, bytes.len() as u64);
    })?;
    assert_eq!(seen, [saved.len() as u64, bytes.len() as u64]);
    assert_eq!(result.failed_sectors, 0);
    assert_eq!(result.bytes as usize, bytes.len());
    assert_eq!(result.sha256, format!("{:x}", Sha256::digest(&bytes)));
    assert_eq!(result.map_sha256, format!("{:x}", Sha256::digest([])));
    assert!(fs::read(dest.join("bad-sectors.jsonl"))?.is_empty());
    let report: serde_json::Value = serde_json::from_slice(&fs::read(dest.join("report.json"))?)?;
    assert_eq!(report, serde_json::to_value(result)?);
    assert!(acquire(&source, &dest, &resume(), &cancel, |_, _| {}).is_err());
    assert_eq!(fs::read(dest.join("image.dd"))?, bytes);
    assert_eq!(fs::read(source)?, bytes);
    Ok(())
}

#[test]
fn never_append_before_validating_both_streams_and_metadata() -> io::Result<()> {
    let (_tmp, source, dest, bytes) = fixture()?;
    interrupt(&source, &dest)?;
    let image = dest.join("image.dd");
    let map = dest.join("bad-sectors.jsonl");
    let metadata = dest.join("acquisition.json");
    let cancel = Cancel::default();
    let saved = fs::read(&image)?;
    let mut bad = saved.clone();
    *bad.last_mut().unwrap() ^= 1;
    fs::write(&image, &bad)?;
    let retry = || acquire(&source, &dest, &resume(), &cancel, |_, _| {});
    assert!(retry().is_err());
    assert_eq!(fs::read(&image)?, bad);
    fs::write(&image, &saved)?;
    let wrong = Options {
        sector_size: 4096,
        ..resume()
    };
    assert!(acquire(&source, &dest, &wrong, &cancel, |_, _| {}).is_err());
    fs::write(&map, b"{\"offset\":0,\"bytes\":512}\n")?;
    assert!(retry().is_err());
    assert_eq!(fs::read(&image)?, saved);
    fs::write(&map, [])?;
    let header = fs::read(&metadata)?;
    fs::write(&metadata, br#"{"path":"../source.E01"}"#)?;
    assert!(retry().is_err());
    fs::write(&metadata, header)?;
    fs::write(dest.join("unrelated"), b"leave")?;
    assert!(retry().is_err());
    assert_eq!(fs::read(dest.join("unrelated"))?, b"leave");
    assert_eq!(fs::read(image)?, saved);
    assert_eq!(fs::read(source)?, bytes);
    Ok(())
}

#[test]
fn changed_source_and_torn_prefix_are_rejected() -> io::Result<()> {
    let (_tmp, source, dest, bytes) = fixture()?;
    interrupt(&source, &dest)?;
    let image = dest.join("image.dd");
    let cancel = Cancel::default();
    let retry = || acquire(&source, &dest, &resume(), &cancel, |_, _| {});
    let saved = fs::read(&image)?;
    fs::write(&image, &saved[1..])?;
    assert!(retry().is_err());
    fs::write(&image, &saved)?;
    fs::write(&source, &bytes[..bytes.len() - 1])?;
    assert!(retry().is_err());
    assert_eq!(fs::read(image)?, saved);
    assert!(!dest.join("report.json").exists());
    Ok(())
}

#[test]
fn invalid_options_inputs_and_collisions_have_no_side_effects() -> io::Result<()> {
    let (_tmp, source, dest, _) = fixture()?;
    let cancel = Cancel::default();
    for sector_size in [0, 128, 768, 131072] {
        let options = Options {
            sector_size,
            ..Options::default()
        };
        assert!(acquire(&source, &dest, &options, &cancel, |_, _| {}).is_err());
    }
    let options = Options::default();
    assert!(
        acquire(
            source.parent().unwrap(),
            &dest,
            &options,
            &cancel,
            |_, _| {}
        )
        .is_err()
    );
    assert!(!dest.exists());
    fs::create_dir(&dest)?;
    fs::write(dest.join("image.dd"), b"private")?;
    for opt in [options, resume()] {
        assert!(acquire(&source, &dest, &opt, &cancel, |_, _| {}).is_err());
    }
    assert_eq!(fs::read(dest.join("image.dd"))?, b"private");
    Ok(())
}

#[test]
fn readback_detects_same_length_corruption_before_publication() -> io::Result<()> {
    let (_tmp, source, dest, _) = fixture()?;
    let cancel = Cancel::default();
    let result = acquire(
        &source,
        &dest,
        &Options::default(),
        &cancel,
        |done, total| {
            if done == total {
                fs::OpenOptions::new()
                    .write(true)
                    .open(dest.join("image.dd"))
                    .unwrap()
                    .write_all(b"damage")
                    .unwrap();
            }
        },
    );
    assert!(result.is_err());
    assert!(!dest.join("report.json").exists());
    Ok(())
}

#[test]
fn resume_after_cancellation_of_final_readback() -> io::Result<()> {
    let (_tmp, source, dest, bytes) = fixture()?;
    let cancel = Cancel::default();
    let result = acquire(
        &source,
        &dest,
        &Options::default(),
        &cancel,
        |done, total| {
            if done == total {
                cancel.cancel();
            }
        },
    );
    assert_eq!(result.unwrap_err().kind(), ErrorKind::Interrupted);
    assert!(!dest.join("report.json").exists());
    let result = acquire(&source, &dest, &resume(), &Cancel::default(), |_, _| {})?;
    assert_eq!(result.sha256, format!("{:x}", Sha256::digest(bytes)));
    Ok(())
}

#[cfg(unix)]
#[test]
fn reject_links_and_aliases_of_managed_files() -> io::Result<()> {
    use std::os::unix::fs::symlink;
    let (_tmp, source, dest, bytes) = fixture()?;
    let root = source.parent().unwrap();
    let cancel = Cancel::default();
    let link = root.join("link");
    symlink(&source, &link)?;
    assert!(acquire(&link, &dest, &Options::default(), &cancel, |_, _| {}).is_err());
    interrupt(&source, &dest)?;
    let alias = root.join("alias");
    symlink(&dest, &alias)?;
    assert!(acquire(&source, &alias, &resume(), &cancel, |_, _| {}).is_err());
    let retry = || acquire(&source, &dest, &resume(), &cancel, |_, _| {});
    for name in ["image.dd", "bad-sectors.jsonl", "acquisition.json"] {
        let member = dest.join(name);
        let outside = root.join(name);
        fs::rename(&member, &outside)?;
        let original = fs::read(&outside)?;
        symlink(&outside, &member)?;
        assert!(retry().is_err());
        fs::remove_file(&member)?;
        fs::hard_link(&outside, &member)?;
        assert!(retry().is_err());
        assert_eq!(fs::read(&outside)?, original);
        fs::remove_file(&member)?;
        fs::rename(&outside, &member)?;
    }
    assert_eq!(fs::read(source)?, bytes);
    Ok(())
}

#[cfg(unix)]
#[test]
fn changing_the_open_source_suppresses_completion() -> io::Result<()> {
    let (_tmp, source, dest, _) = fixture()?;
    let result = acquire(
        &source,
        &dest,
        &Options::default(),
        &Cancel::default(),
        |done, total| {
            if done == total {
                fs::OpenOptions::new()
                    .append(true)
                    .open(&source)
                    .unwrap()
                    .write_all(b"+")
                    .unwrap();
            }
        },
    );
    assert!(result.is_err());
    assert!(!dest.join("report.json").exists());
    Ok(())
}

#[cfg(windows)]
#[test]
fn resumed_append_does_not_mutate_another_hard_link() -> io::Result<()> {
    let (_tmp, source, dest, bytes) = fixture()?;
    interrupt(&source, &dest)?;
    let image = dest.join("image.dd");
    let alias = source.with_extension("alias");
    fs::hard_link(&image, &alias)?;
    let saved = fs::read(&alias)?;
    acquire(&source, &dest, &resume(), &Cancel::default(), |_, _| {})?;
    assert_eq!(fs::read(image)?, bytes);
    assert_eq!(fs::read(alias)?, saved);
    Ok(())
}

#[test]
fn a_live_acquisition_refuses_a_concurrent_resume() -> io::Result<()> {
    let (_tmp, source, dest, bytes) = fixture()?;
    let cancel = Cancel::default();
    let mut tried = false;
    let result = acquire(&source, &dest, &Options::default(), &cancel, |_, _| {
        if !tried {
            tried = true;
            assert!(acquire(&source, &dest, &resume(), &cancel, |_, _| {}).is_err());
        }
    })?;
    assert!(tried);
    assert_eq!(result.sha256, format!("{:x}", Sha256::digest(bytes)));
    Ok(())
}
