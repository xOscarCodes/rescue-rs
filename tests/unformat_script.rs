#[path = "common/orphan.rs"]
mod orphan;
use orphan::{SCRIPT, SESSION, volume};
use rescue::{Cancel, Event, Integrity, Options, photorec_cmd, photorec_session, run, verify};
use std::{fs, io};

#[test]
fn fat_pass_uses_resolved_volume_and_sector_size_then_verifies() -> io::Result<()> {
    let cancel = Cancel::default();
    for ss in [512usize, 1024, 2048, 4096] {
        let dir = tempfile::tempdir()?;
        let image = dir.path().join("disk");
        let output = dir.path().join("export");
        let mut disk = vec![0; ss * 140];
        disk[450] = 0x01;
        disk[454] = 8;
        disk[458] = 128;
        disk[510..512].copy_from_slice(&[0x55, 0xaa]);
        disk[8 * ss..136 * ss].copy_from_slice(&volume(ss));
        fs::write(&image, &disk)?;
        let script = SCRIPT.replace("partition_none", "partition_i386,1");
        let opts = photorec_cmd::parse(&script)?.resolve(&image, ss as u32, &cancel)?;
        assert_eq!(opts.unformat_sector, Some(ss as u32));
        assert_eq!(opts.offset, (8 * ss) as u64);
        assert_eq!(opts.length, Some((128 * ss) as u64));
        let mut dry = vec![];
        let stats = run(&image, None, &opts, &cancel, |event| {
            if let Event::Found(f) = event {
                dry.push(f);
            }
        })?;
        assert_eq!(stats.files, 1);
        assert_eq!(dry[0].offset, (28 * ss) as u64);
        assert_eq!(dry[0].integrity, Integrity::Estimated);
        assert!(dry[0].filename.is_none() && !output.exists());
        let mut saved = vec![];
        run(&image, Some(&output), &opts, &cancel, |event| {
            if let Event::Found(f) = event {
                saved.push(f);
            }
        })?;
        assert_eq!(saved[0].size, (ss * 2 + 5) as u64);
        let file = output.join(saved[0].filename.as_deref().unwrap());
        assert_eq!(fs::read(file)?, vec![0x5a; ss * 2 + 5]);
        assert!(verify(&output)?.ok());
        assert_eq!(fs::read(&image)?, disk);
        let changed = dir.path().join("changed");
        disk.extend([1; 512]);
        fs::write(&image, &disk)?;
        assert!(run(&image, Some(&changed), &opts, &cancel, |_| {}).is_err());
        assert!(!changed.exists());
    }
    Ok(())
}

#[test]
fn fat_session_intersects_complete_cluster_runs_and_never_resumes_as_a_carve() -> io::Result<()> {
    let cancel = Cancel::default();
    let dir = tempfile::tempdir()?;
    let image = dir.path().join("disk");
    let output = dir.path().join("export");
    let session = dir.path().join("saved.ses");
    fs::write(&image, volume(512))?;
    fs::write(&session, SESSION)?;
    let opts = Options::default();
    let stats =
        photorec_session::run(&image, &session, 512, Some(&output), &opts, &cancel, |_| {})?;
    assert_eq!((stats.files, stats.bytes), (1, 1029));
    assert!(verify(&output)?.ok());
    let other = dir.path().join("other");
    let command = photorec_cmd::parse(SCRIPT)?.resolve(&image, 512, &cancel)?;
    assert!(
        rescue::resume_targeted(&image, &output, &other, &command, &[], &[], &cancel, |_| {})
            .is_err()
    );
    assert!(
        rescue::run_targeted(&image, Some(&other), &command, &[0], &[], &cancel, |_| {}).is_err()
    );
    assert!(!other.exists());
    // An omitted slack sector invalidates the whole rounded extent.
    for clipped in [
        SESSION.replace("20-23", "20-22"),
        SESSION.replace("20-23", "21-23"),
        SESSION.replace("10-17", "11-17"),
        SESSION.replace("unformat,inter", "unformat,16,inter"),
    ] {
        fs::write(&session, clipped)?;
        let mut found = false;
        let result = photorec_session::run(&image, &session, 512, None, &opts, &cancel, |event| {
            found |= matches!(event, Event::Found(_));
        });
        assert!(!found);
        if let Ok(stats) = result {
            assert_eq!(stats.files, 0);
        }
    }
    assert_eq!(fs::read(&image)?, volume(512));
    Ok(())
}

#[cfg(feature = "cli")]
#[test]
fn direct_script_creates_only_the_fat_export() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("disk"), volume(512))?;
    let run = std::process::Command::new(env!("CARGO_BIN_EXE_rescue"))
        .current_dir(dir.path())
        .args(["/d", "saved", "/cmd", "disk", SCRIPT])
        .output()?;
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let output = dir.path().join("saved");
    assert!(verify(&output)?.ok());
    assert_eq!(
        fs::read_to_string(output.join("manifest.jsonl"))?
            .lines()
            .count(),
        1
    );
    Ok(())
}
