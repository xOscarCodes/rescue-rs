use rescue::{Cancel, Options, Stats, remaining, run, verify};
use sha2::{Digest, Sha256};
use std::{fs, io, path::Path};

const AU: &[u8] = b".snd\0\0\0\x18\0\0\0\x04\0\0\0\x02\0\0\x1f\x40\0\0\0\x01abcd";

fn carve(root: &Path, b: &[u8], opts: Options) -> io::Result<Stats> {
    let path = root.join("disk");
    fs::write(&path, b)?;
    let opts = Options {
        formats: vec!["au".into()],
        ..opts
    };
    run(
        &path,
        Some(&root.join("out")),
        &opts,
        &Cancel::default(),
        |_| {},
    )
}

#[test]
fn compact_only_the_search_window_and_hash_the_exact_output() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let tail = vec![0xaa; 300001];
    let bytes = [b"skipAB".as_slice(), AU, AU, b"CD", AU, &tail, b"skip"].concat();
    let opts = Options {
        offset: 4,
        length: Some(bytes.len() as u64 - 8),
        ..Options::default()
    };
    let stats = carve(root, &bytes, opts)?;
    let output = root.join("remaining.dd");
    let report = remaining(
        &root.join("disk"),
        &root.join("out"),
        &output,
        &Cancel::default(),
    )?;
    assert_eq!(
        (report.range_offset, report.total, report.files),
        (4, stats.total, 3)
    );
    assert_eq!((report.carved_bytes, report.runs), (84, 3));
    let expected = [b"ABCD".as_slice(), &tail].concat();
    assert_eq!(report.bytes, expected.len() as u64);
    assert_eq!(report.sha256, format!("{:x}", Sha256::digest(&expected)));
    assert_eq!(fs::read(output)?, expected);
    assert_eq!(fs::read(root.join("disk"))?, bytes);
    assert!(verify(&root.join("out"))?.ok());
    Ok(())
}

#[test]
fn reordered_fragments_and_overlapping_findings_are_unioned() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let run = root.join("out");
    fs::create_dir(&run)?;
    let image: Vec<u8> = (0..2560).map(|i| (i / 512) as u8).collect();
    let path = root.join("disk");
    fs::write(&path, &image)?;
    let fragmented = [&image[..512], &image[1536..2048], &image[512..531]].concat();
    let nested = &image[400..600];
    let first = "f0000000000000000.fragmented.png";
    let second = "f0000000000000190.au";
    fs::write(run.join(first), &fragmented)?;
    fs::write(run.join(second), nested)?;
    let row1 = serde_json::json!({
        "offset": 0, "size": fragmented.len(), "filename": first, "extension": "png",
        "integrity": "checksum", "sha256": format!("{:x}", Sha256::digest(&fragmented)),
        "fragments": [{"offset":0,"size":512},{"offset":1536,"size":512},
                      {"offset":512,"size":19}]
    });
    let row2 = serde_json::json!({
        "offset": 400, "size": nested.len(), "filename": second, "extension": "au",
        "integrity": "structural", "sha256": format!("{:x}", Sha256::digest(nested))
    });
    fs::write(run.join("manifest.jsonl"), format!("{row1}\n{row2}\n"))?;
    let stats = Stats {
        total: 2560,
        scanned: 2560,
        files: 2,
        candidates: 2,
        fragmented: 1,
        fragment_block_size: 512,
        bytes: (fragmented.len() + nested.len()) as u64,
        ..Stats::default()
    };
    fs::write(run.join("summary.json"), serde_json::to_vec(&stats)?)?;
    let out = root.join("remaining.dd");
    let report = remaining(&path, &run, &out, &Cancel::default())?;
    assert_eq!((report.runs, report.carved_bytes), (2, 1112));
    assert_eq!(fs::read(out)?, [&image[600..1536], &image[2048..]].concat());
    // Without a source descriptor, every read still has to match the
    // digest in the verified manifest. Change the noncontiguous piece.
    let mut wrong = image;
    wrong[1540] ^= 1;
    fs::write(&path, wrong)?;
    let bad = root.join("bad");
    assert!(remaining(&path, &run, &bad, &Cancel::default()).is_err());
    assert!(!bad.exists());
    Ok(())
}

#[test]
fn free_space_excludes_allocated_clusters_and_clips_the_last_run() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let mut image = vec![0; 12 * 512];
    image[11..24].copy_from_slice(&[0, 2, 1, 1, 0, 1, 16, 0, 12, 0, 0xf8, 1, 0]);
    image[510..512].copy_from_slice(&[0x55, 0xaa]);
    // Data starts at sector 3. Allocate clusters 2 and 4.
    image[512..520].copy_from_slice(&[0xf8, 255, 255, 255, 15, 0, 255, 15]);
    image[3 * 512..].fill(0xee);
    image[3 * 512..3 * 512 + AU.len()].copy_from_slice(AU);
    image[4 * 512..5 * 512].fill(0x44);
    image[4 * 512..4 * 512 + AU.len()].copy_from_slice(AU);
    image[6 * 512..7 * 512].fill(0x66);
    let opts = Options {
        length: Some(6 * 512 + 19),
        unallocated: true,
        ..Options::default()
    };
    let stats = carve(root, &image, opts)?;
    assert_eq!(stats.files, 1);
    let out = root.join("remaining.dd");
    let report = remaining(
        &root.join("disk"),
        &root.join("out"),
        &out,
        &Cancel::default(),
    )?;
    assert_eq!(report.skipped_allocated, 5 * 512);
    assert_eq!((report.runs, report.carved_bytes), (2, 28));
    assert_eq!(
        fs::read(out)?,
        [vec![0x44; 512 - 28], vec![0x66; 19]].concat()
    );

    // Move the manifest row to identical bytes in an allocated cluster.
    // Local file checks and source hashes both pass, but the map must fail.
    let run = root.join("out");
    let manifest = run.join("manifest.jsonl");
    let mut row: rescue::Finding = serde_json::from_slice(&fs::read(&manifest)?)?;
    let name = "f0000000000000600.au";
    fs::rename(run.join(row.filename.unwrap()), run.join(name))?;
    row.filename = Some(name.into());
    row.offset = 3 * 512;
    fs::write(manifest, format!("{}\n", serde_json::to_string(&row)?))?;
    assert!(verify(&run)?.ok());
    let bad = root.join("bad");
    let err = remaining(&root.join("disk"), &run, &bad, &Cancel::default()).unwrap_err();
    assert!(err.to_string().contains("search space"));
    assert!(!bad.exists());
    Ok(())
}

#[test]
fn complete_or_empty_coverage_and_source_identity() -> io::Result<()> {
    for input in [AU, b"unknown".as_slice(), b""] {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let run = root.join("out");
        carve(root, input, Options::default())?;
        let out = root.join("remaining.dd");
        let expected = if input == AU { b"".as_slice() } else { input };
        let report = remaining(&root.join("disk"), &run, &out, &Cancel::default())?;
        assert_eq!(fs::read(out)?, expected);
        assert_eq!(report.runs, u64::from(!expected.is_empty()));
        assert_eq!(report.sha256, format!("{:x}", Sha256::digest(expected)));
        let bad = root.join("wrong");
        fs::write(root.join("disk"), [input, b"extra"].concat())?;
        assert!(remaining(&root.join("disk"), &run, &bad, &Cancel::default()).is_err());
        assert!(!bad.exists());
    }
    Ok(())
}

#[test]
fn failures_leave_no_output_and_existing_paths_untouched() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let mut stats = carve(root, &[b"head".as_slice(), AU].concat(), Options::default())?;
    let path = root.join("disk");
    let run = root.join("out");
    let out = root.join("remaining.dd");
    let export = |output: &Path| remaining(&path, &run, output, &Cancel::default());
    assert!(export(&run.join("bad")).is_err());
    assert!(export(&path).is_err());
    let stop = Cancel::default();
    stop.cancel();
    assert_eq!(
        remaining(&path, &run, &out, &stop).unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
    let summary = run.join("summary.json");
    stats.skipped_unselected = 4;
    fs::write(&summary, serde_json::to_vec(&stats)?)?;
    assert!(export(&out).is_err());
    stats.skipped_unselected = 0;
    stats.cancelled = true;
    fs::write(&summary, serde_json::to_vec(&stats)?)?;
    assert!(export(&out).is_err());
    stats.cancelled = false;
    fs::write(&summary, serde_json::to_vec(&stats)?)?;
    fs::write(run.join("f0000000000000004.au"), vec![0; AU.len()])?;
    assert!(export(&out).is_err());
    assert_eq!(fs::read_dir(root)?.count(), 2);
    assert_eq!(fs::read(&path)?, [b"head".as_slice(), AU].concat());
    Ok(())
}

#[cfg(unix)]
#[test]
fn refuses_symlinked_destinations_including_an_alias_of_the_run() -> io::Result<()> {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    carve(root, b"not a file", Options::default())?;
    let run = root.join("out");
    let link = root.join("alias");
    symlink(&run, &link)?;
    let dangling = root.join("dangling");
    symlink(root.join("missing"), &dangling)?;
    for target in [link.join("remaining.dd"), dangling.clone()] {
        assert!(remaining(&root.join("disk"), &run, &target, &Cancel::default()).is_err());
    }
    assert!(verify(&run)?.ok());
    assert!(dangling.is_symlink());
    assert!(!root.join("missing").exists());
    Ok(())
}
