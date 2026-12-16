//! End-to-end tests through the public library, using self-contained 1x1 images.
use rescue::{Cancel, Event, Finding, Integrity, Options, Stats, View, ai, run, verify};
use std::{
    fs,
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\0\0\0\0\x3a\x7e\x9b\x55\
    \0\0\0\nIDAT\x78\x9c\x63\xa8\x07\0\0\x81\0\x80\xd3\x94\x53\x4a\0\0\0\0IEND\xae\x42\x60\x82";
const GIF: &[u8] = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\
    \0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;";
const PNG_HASH: &str = "a33d733c2af2a9899ceee25d87998e92d5612ca829f4ac7666e5fb0465ed8c45";
const GIF_HASH: &str = "6c63cc5063ac82d8bbc925f9a31adf3a87f1510c021e0fde51854d60484b5019";

fn options() -> Options {
    Options {
        formats: vec!["png".into(), "gif".into()],
        threads: 4,
        chunk_size: 16,
        ..Options::default()
    }
}

fn scan(image: &Path, dest: Option<&Path>, opts: &Options) -> io::Result<Vec<Finding>> {
    let mut found = Vec::new();
    let mut progress: Vec<Stats> = Vec::new();
    let stats = run(image, dest, opts, &Cancel::default(), |event| match event {
        Event::Found(f) => found.push(f),
        Event::Progress(s) => progress.push(s),
    })?;
    let total = opts
        .length
        .unwrap_or(fs::metadata(image)?.len() - opts.offset);
    assert_eq!((stats.total, stats.scanned), (total, total));
    assert_eq!(stats.files, found.len() as u64);
    assert_eq!(stats.bytes, found.iter().map(|f| f.size).sum::<u64>());
    assert_eq!(stats.files + stats.rejected, stats.candidates);
    assert!(!stats.cancelled);
    assert_eq!(progress.first().unwrap().scanned, 0);
    for pair in progress.windows(2) {
        assert!(pair[0].scanned <= pair[1].scanned);
        assert!(pair[0].files <= pair[1].files);
        assert!(pair[0].bytes <= pair[1].bytes);
    }
    assert_eq!(
        serde_json::to_value(progress.last())?,
        serde_json::to_value(&stats)?
    );
    if let Some(dir) = dest {
        let summary: Stats = serde_json::from_slice(&fs::read(dir.join("summary.json"))?)?;
        assert_eq!(serde_json::to_value(summary)?, serde_json::to_value(stats)?);
        let manifest = fs::read_to_string(dir.join("manifest.jsonl"))?;
        assert_eq!(manifest.lines().count(), found.len());
        for (line, finding) in manifest.lines().zip(&found) {
            assert_eq!(line, serde_json::to_string(finding)?);
        }
        assert!(verify(dir)?.ok());
    } else {
        assert!(
            found
                .iter()
                .all(|f| f.sha256.is_none() && f.filename.is_none())
        );
    }
    Ok(found)
}

fn offsets(files: &[Finding]) -> Vec<u64> {
    files.iter().map(|f| f.offset).collect()
}

#[test]
fn adjacent_files_are_byte_exact_across_worker_and_chunk_counts() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let image = d.path().join("source.img");
    let bytes = [&[b'.'; 13][..], PNG, GIF, b"...", PNG].concat();
    fs::write(&image, &bytes)?;
    let mut reference = None;
    for (threads, chunk_size) in [(1, 512), (4, 16), (2, 1)] {
        let opts = Options {
            threads,
            chunk_size,
            ..options()
        };
        let dir = d.path().join(threads.to_string());
        let found = scan(&image, Some(&dir), &opts)?;
        assert_eq!(offsets(&found), [13, 80, 118]);
        let png = (PNG, "png", PNG_HASH, Integrity::Checksum);
        let gif = (GIF, "gif", GIF_HASH, Integrity::Structural);
        for (f, (expected, ext, digest, integrity)) in found.iter().zip([png, gif, png]) {
            assert_eq!(f.size, expected.len() as u64);
            assert_eq!(f.extension, ext);
            assert_eq!(f.integrity, integrity);
            assert_eq!(f.sha256.as_deref(), Some(digest));
            let name = format!("f{:016x}.{ext}", f.offset);
            assert_eq!(f.filename.as_ref(), Some(&name));
            assert_eq!(fs::read(dir.join(name))?, expected);
        }
        let manifest = fs::read(dir.join("manifest.jsonl"))?;
        if let Some(prev) = &reference {
            assert_eq!(prev, &manifest);
        } else {
            reference = Some(manifest);
        }
    }
    assert_eq!(fs::read(image)?, bytes);
    Ok(())
}

#[test]
fn dense_adjacent_gifs_fit_the_probe_budget() -> io::Result<()> {
    let mut image = tempfile::NamedTempFile::new()?;
    image.write_all(&GIF.repeat(10_000))?;
    let found = scan(image.path(), None, &Options::default())?;
    assert_eq!(found.len(), 10_000);
    for (i, file) in found.iter().enumerate() {
        assert_eq!(file.offset, (i * GIF.len()) as u64);
        assert_eq!(file.size, GIF.len() as u64);
        assert_eq!(file.extension, "gif");
    }
    Ok(())
}

#[test]
fn dry_scan_never_reads_past_the_selected_range() -> io::Result<()> {
    let mut image = tempfile::NamedTempFile::new()?;
    image.write_all(&[PNG, GIF].concat())?;
    for (offset, length, expected) in [
        (0, 102, vec![0, 67]),
        (1, 101, vec![67]),
        (0, 101, vec![0]),
        (102, 0, vec![]),
    ] {
        let opts = Options {
            offset,
            length: Some(length),
            ..options()
        };
        assert_eq!(offsets(&scan(image.path(), None, &opts)?), expected);
    }
    let opts = Options {
        formats: vec!["gif".into()],
        ..options()
    };
    assert_eq!(offsets(&scan(image.path(), None, &opts)?), [67]);
    Ok(())
}

// Use a sparse file on Linux, scanning only 102 bytes across the 32-bit boundary.
#[cfg(target_os = "linux")]
#[test]
fn absolute_offsets_span_four_gibibytes() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let image = d.path().join("sparse.img");
    let mut file = fs::File::create(&image)?;
    let offset = (1_u64 << 32) - 3;
    file.seek(SeekFrom::Start(offset))?;
    file.write_all(&[PNG, GIF].concat())?;
    drop(file);
    let dir = d.path().join("out");
    let opts = Options {
        offset,
        length: Some(102),
        ..options()
    };
    let found = scan(&image, Some(&dir), &opts)?;
    assert_eq!(offsets(&found), [offset, offset + 67]);
    assert_eq!(fs::read(dir.join("f00000000fffffffd.png"))?, PNG);
    assert_eq!(fs::read(dir.join("f0000000100000040.gif"))?, GIF);
    Ok(())
}

#[test]
fn partial_is_opt_in_and_does_not_accept_bad_checksums() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let image = d.path().join("damaged.img");
    let mut damaged = [PNG, GIF, &PNG[..64]].concat();
    damaged[51] ^= 1; // First byte of the IDAT CRC.
    fs::write(&image, &damaged)?;
    assert_eq!(offsets(&scan(&image, None, &options())?), [67]);
    let opts = Options {
        partial: true,
        // Include ICO. The PNG dimensions at offset 17 match its magic but fail validation.
        formats: vec![],
        ..options()
    };
    let dir = d.path().join("out");
    let found = scan(&image, Some(&dir), &opts)?;
    assert_eq!(offsets(&found), [67, 102]);
    assert_eq!(found[1].integrity, Integrity::Partial);
    assert_eq!(
        fs::read(dir.join("f0000000000000066.partial.png"))?,
        &PNG[..64]
    );

    // An unfinished IDAT payload must stop at the next candidate, even in another batch.
    let mut short = PNG[..50].to_vec();
    short[33..37].copy_from_slice(&100u32.to_be_bytes());
    fs::write(&image, [&short[..], GIF].concat())?;
    let dir = d.path().join("tail");
    let found = scan(&image, Some(&dir), &opts)?;
    assert_eq!(offsets(&found), [0, 50]);
    assert_eq!(found[0].integrity, Integrity::Partial);
    assert_eq!(fs::read(dir.join("f0000000000000000.partial.png"))?, short);
    assert_eq!(found[1].sha256.as_deref(), Some(GIF_HASH));
    Ok(())
}

fn png_with_ancillary(payload: &[u8]) -> Vec<u8> {
    let mut data = PNG[..33].to_vec();
    data.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    data.extend_from_slice(b"raNd");
    data.extend_from_slice(payload);
    data.extend_from_slice(&crc32fast::hash(&data[37..]).to_be_bytes());
    data.extend_from_slice(&PNG[33..]);
    data
}

#[test]
fn only_a_valid_outer_file_suppresses_nested_hits() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let image = d.path().join("nested.img");
    let mut bytes = [png_with_ancillary(GIF).as_slice(), GIF].concat();
    fs::write(&image, &bytes)?;
    assert_eq!(offsets(&scan(&image, None, &options())?), [0, 114]);
    let opts = Options {
        embedded: true,
        ..options()
    };
    let dir = d.path().join("out");
    let found = scan(&image, Some(&dir), &opts)?;
    assert_eq!(offsets(&found), [0, 41, 114]);
    assert_eq!(fs::read(dir.join("f0000000000000029.gif"))?, GIF);
    bytes[76] ^= 1; // Damage the ancillary CRC only.
    fs::write(&image, bytes)?;
    assert_eq!(offsets(&scan(&image, None, &options())?), [41, 114]);
    Ok(())
}

#[test]
fn large_payload_is_copied_across_multiple_buffers() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let image = d.path().join("large.img");
    let png = png_with_ancillary(&vec![0x55; 256 * 1024 + 1]);
    fs::write(&image, [png.as_slice(), GIF].concat())?;
    let opts = Options {
        chunk_size: 8191,
        ..options()
    };
    let dir = d.path().join("out");
    let found = scan(&image, Some(&dir), &opts)?;
    assert_eq!(offsets(&found), [0, png.len() as u64]);
    assert_eq!(fs::read(dir.join("f0000000000000000.png"))?, png);
    assert_eq!(found[1].sha256.as_deref(), Some(GIF_HASH));
    Ok(())
}

#[test]
fn output_quotas_preserve_only_committed_files() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let image = d.path().join("limits.img");
    fs::write(&image, [PNG, GIF].concat())?;
    let exact = Options {
        max_file_size: 67,
        max_files: 2,
        max_output_bytes: 102,
        ..options()
    };
    assert_eq!(
        offsets(&scan(&image, Some(&d.path().join("ok")), &exact)?),
        [0, 67]
    );
    let smaller = Options {
        max_file_size: 66,
        ..options()
    };
    assert_eq!(offsets(&scan(&image, None, &smaller)?), [67]);
    for (max_files, max_output_bytes) in [(1, 102), (2, 101)] {
        let dir = d.path().join(max_files.to_string());
        let opts = Options {
            max_files,
            max_output_bytes,
            ..options()
        };
        let err = run(&image, Some(&dir), &opts, &Cancel::default(), |_| {}).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(!dir.join("summary.json").exists());
        assert_eq!(fs::read(dir.join("f0000000000000000.png"))?, PNG);
        let report = verify(&dir)?;
        assert_eq!((report.checked, report.failed, report.extra), (1, 0, 0));
        assert!(!report.completed);
    }
    Ok(())
}

#[test]
fn cancellation_preserves_an_incomplete_but_verifiable_prefix() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let image = d.path().join("source.img");
    fs::write(&image, [PNG, GIF, PNG].concat())?;
    let token = Cancel::default();
    token.clone().cancel();
    let empty = run(&image, None, &options(), &token, |_| {})?;
    assert!(empty.cancelled);
    assert_eq!((empty.files, empty.scanned), (0, 0));

    let token = Cancel::default();
    let dir = d.path().join("out");
    let mut last = Stats::default();
    let stats = run(&image, Some(&dir), &options(), &token, |e| match e {
        Event::Found(_) => token.cancel(),
        Event::Progress(s) => last = s,
    })?;
    assert!(stats.cancelled && last.cancelled);
    assert_eq!((stats.files, stats.bytes), (1, 67));
    let summary: Stats = serde_json::from_slice(&fs::read(dir.join("summary.json"))?)?;
    assert_eq!(
        serde_json::to_value(summary)?,
        serde_json::to_value(&stats)?
    );
    assert_eq!(serde_json::to_value(last)?, serde_json::to_value(stats)?);
    assert_eq!(fs::read(dir.join("f0000000000000000.png"))?, PNG);
    let report = verify(&dir)?;
    assert_eq!((report.checked, report.failed, report.extra), (1, 0, 0));
    assert!(!report.completed && !report.ok());
    Ok(())
}

#[test]
fn verification_detects_content_changes_renames_and_wrong_totals() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let image = d.path().join("source.img");
    let dir = d.path().join("out");
    fs::write(&image, [PNG, GIF].concat())?;
    scan(&image, Some(&dir), &options())?;
    let png = dir.join("f0000000000000000.png");
    let mut changed = PNG.to_vec();
    changed[43] ^= 1;
    fs::write(&png, changed)?;
    let report = verify(&dir)?;
    assert_eq!((report.checked, report.failed, report.extra), (2, 1, 0));
    assert!(!report.ok());
    fs::write(&png, PNG)?;
    let moved = dir.join("renamed.png");
    fs::rename(&png, &moved)?;
    let report = verify(&dir)?;
    assert_eq!((report.failed, report.extra), (1, 1));
    fs::rename(moved, png)?;
    assert!(verify(&dir)?.ok());
    let summary = dir.join("summary.json");
    let mut stats: Stats = serde_json::from_slice(&fs::read(&summary)?)?;
    stats.bytes += 1;
    fs::write(summary, serde_json::to_vec(&stats)?)?;
    assert!(!verify(&dir)?.completed);
    Ok(())
}

#[test]
fn existing_destinations_and_invalid_ranges_leave_evidence_untouched() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let image = d.path().join("source.img");
    fs::write(&image, PNG)?;
    let run_to =
        |dir: &Path, opts: &Options| run(&image, Some(dir), opts, &Cancel::default(), |_| {});
    for dest in [d.path(), image.as_path()] {
        assert!(run_to(dest, &options()).is_err());
    }
    let new = d.path().join("out");
    for (offset, length) in [(68, None), (1, Some(u64::MAX))] {
        assert!(
            run_to(
                &new,
                &Options {
                    offset,
                    length,
                    ..options()
                }
            )
            .is_err()
        );
    }
    assert_eq!(fs::read_dir(d.path())?.count(), 1);
    assert_eq!(fs::read(image)?, PNG);
    Ok(())
}

#[test]
fn extended_signature_with_offset_stops_at_the_next_file() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let image = d.path().join("source.img");
    let dir = d.path().join("out");
    // An invalid GIF inside the estimate cannot establish a new boundary.
    let diskimage = [&[b'.'; 12][..], b"SPCIGIF89a\0\0xyz"].concat();
    fs::write(&image, [&b".."[..], &diskimage, GIF].concat())?;
    let mut opts = Options {
        formats: vec!["diskimage".into(), "gif".into()],
        chunk_size: 3,
        ..options()
    };
    assert!(run(&image, None, &opts, &Cancel::default(), |_| {}).is_err());
    opts.extended = true;
    let found = scan(&image, Some(&dir), &opts)?;
    assert_eq!(offsets(&found), [2, 2 + diskimage.len() as u64]);
    assert_eq!(found[0].integrity, Integrity::Estimated);
    assert_eq!(
        fs::read(dir.join("f0000000000000002.estimated.diskimage"))?,
        diskimage
    );
    assert_eq!(found[1].sha256.as_deref(), Some(GIF_HASH));
    Ok(())
}

#[test]
fn local_model_only_annotates_findings() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let image = d.path().join("source.img");
    fs::write(&image, [PNG, GIF].concat())?;
    let samples = d.path().join("samples");
    for (label, sample) in [("gray", PNG), ("indexed", GIF)] {
        let class = samples.join(label);
        fs::create_dir_all(&class)?;
        fs::write(class.join("one"), sample)?;
    }
    let model = d.path().join("model.json");
    assert_eq!(ai::train(&samples, &model)?, 2);
    let baseline = scan(&image, Some(&d.path().join("plain")), &options())?;
    let opts = Options {
        ai_model: Some(model),
        ..options()
    };
    let mut labeled = scan(&image, Some(&d.path().join("labeled")), &opts)?;
    assert_eq!(labeled.len(), 2);
    for (f, expected) in labeled.iter_mut().zip(["gray", "indexed"]) {
        let prediction = f.prediction.take().unwrap();
        assert_eq!(prediction.label, expected);
        assert!((prediction.similarity - 1.0).abs() < 1e-12);
    }
    assert_eq!(labeled, baseline);
    Ok(())
}

#[test]
fn views_have_independent_cursors_and_checked_boundaries() -> io::Result<()> {
    let mut file = tempfile::tempfile()?;
    file.write_all(b"xxabcdefyy")?;
    let cancel = Cancel::default();
    let mut slice = View::new(&file, 2, 6, &cancel)?;
    let mut copy = slice.clone();
    assert_eq!(slice.seek(SeekFrom::End(-2))?, 4);
    assert!(slice.seek(SeekFrom::Current(3)).is_err());
    let mut pair = [0; 2];
    slice.read_exact(&mut pair)?;
    assert_eq!(&pair, b"ef");
    assert_eq!(slice.read(&mut pair)?, 0);
    copy.read_exact(&mut pair)?;
    assert_eq!(&pair, b"ab");
    assert_eq!(
        slice.read_at(5, &mut pair).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
    assert!(View::new(&file, u64::MAX, 1, &cancel).is_err());
    cancel.cancel();
    assert!(copy.read_at(0, &mut pair).is_err());
    Ok(())
}
