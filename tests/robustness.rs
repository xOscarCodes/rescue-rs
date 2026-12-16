//! Reproducible synthetic input tests. No downloaded samples or external programs.
use rescue::{Cancel, Event, Finding, Integrity, Options, Stats, disk, fat, run, verify};
use std::{fs, io, path::Path};

// One complete audio file and several incomplete headers that reach the parsers.
const AU: &[u8] = b".snd\0\0\0\x18\0\0\0\x04\0\0\0\x02\0\0\x1f\x40\0\0\0\x01abcd";
const HEADERS: &[(usize, &[u8])] = &[
    (0, b"\xff\xd8\xff\xe1\0\x08"),
    (0, b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"),
    (0, b"GIF87a\x01\0\x01\0"),
    (0, b"GIF89a\x01\0\x01\0"),
    (0, b"PK\x03\x04\x14\0\x08\0"),
    (0, b"%PDF-1.7\nxref\nstartxref\n9\n%%EOF"),
    (0, b"RIFF\x14\0\0\0WAVEfmt "),
    (0, b"\0\0\0\x10ftypisom\0\0\0\0\0\0\0\x01mdat"),
    (0, b"BM\x1e\0\0\0\0\0\0\0\x1a\0\0\0\x0c\0\0\0"),
    (0, b"SQLite format 3\0\x02\0\x01\x01\0\x40\x20\x20"),
    (0, b"7z\xbc\xaf'\x1c\0\x04"),
    (257, b"ustar"),
    (0, b"\x1f\x8b\x08\0\0\0\0\0\0\0"),
    (0, b"II*\0\x08\0\0\0\x02\0"),
    (0, b"MM\0*\0\0\0\x08\0\x02"),
    (0, b"FORM\0\0\0\x20AIFF"),
    (0, AU),
    (0, b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk"),
    (0, b"MSCF\0\0\0\0"),
    (0, b"OggS\0\x02"),
    (0, b"\0\0\x01\0\x01\0"),
    (0, b"8BPS\0\x01\0\0\0\0\0\0"),
    (0, b"qoif\0\0\0\x01\0\0\0\x01\x03\0"),
];

struct Rng(u32);

impl Rng {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as usize % limit
    }

    fn mutate(&mut self, bytes: &mut [u8]) {
        for _ in 0..1 + self.below(6) {
            bytes[self.below(bytes.len())] ^= 1 << self.below(8);
        }
    }
}

fn dry(image: &Path, opts: &Options) -> io::Result<(u64, Vec<Finding>)> {
    let mut found = vec![];
    let scanned = opts.length.unwrap();
    let stats = run(image, None, opts, &Cancel::default(), |event| {
        if let Event::Found(f) = event {
            assert!(f.size > 0 && f.size <= opts.max_file_size);
            assert!(f.offset >= opts.offset);
            assert!(f.offset.checked_add(f.size).unwrap() <= opts.offset + scanned);
            assert!(f.integrity != Integrity::Partial || opts.partial);
            assert!(f.integrity != Integrity::Estimated || opts.extended);
            found.push(f);
        }
    })?;
    for pair in found.windows(2) {
        assert!(pair[0].offset < pair[1].offset);
        if !opts.embedded {
            assert!(pair[0].offset + pair[0].size <= pair[1].offset);
        }
    }
    assert_eq!((stats.total, stats.scanned), (scanned, scanned));
    assert_eq!(stats.candidates, stats.rejected + stats.files);
    assert_eq!(stats.files, found.len() as u64);
    assert_eq!(stats.bytes, found.iter().map(|f| f.size).sum::<u64>());
    Ok((stats.candidates, found))
}

#[test]
fn mutated_headers_agree_across_chunks_and_workers() -> io::Result<()> {
    let mut rng = Rng(0x7cb4_931d);
    let tmp = tempfile::tempdir()?;
    let image = tmp.path().join("synthetic.img");
    for &(padding, header) in HEADERS {
        for trial in 0..10 {
            let mut selected = vec![0x55; padding];
            selected.extend(header);
            match trial {
                0 => (),
                1 => selected.truncate(padding + rng.below(header.len())),
                _ => {
                    let len = 32 + rng.below(512);
                    selected.extend((0..len).map(|_| rng.below(256) as u8));
                    if trial % 2 == 0 {
                        rng.mutate(&mut selected[padding..padding + header.len()]);
                    }
                    selected.extend(AU);
                }
            }
            // Valid files just outside both boundaries must never appear.
            let bytes = [AU, &selected, AU].concat();
            fs::write(&image, &bytes)?;
            let mut opts = Options {
                offset: AU.len() as u64,
                length: Some(selected.len() as u64),
                threads: 1,
                chunk_size: 4096,
                partial: trial % 2 == 1,
                embedded: trial % 3 == 0,
                extended: trial == 9,
                ..Options::default()
            };
            if trial == 5 {
                opts.max_file_size = 1 + rng.below(64) as u64;
            }
            let serial = dry(&image, &opts)?;
            if trial == 0 {
                assert!(serial.0 > 0, "header {header:?} never reached a probe");
            }
            opts.threads = 3;
            opts.chunk_size = 7 + rng.below(97);
            assert_eq!(
                serial,
                dry(&image, &opts)?,
                "trial {trial}, header {header:?}"
            );
            assert_eq!(fs::read(&image)?, bytes);
        }
    }
    Ok(())
}

#[test]
fn mutated_disk_metadata_never_yields_an_out_of_bounds_range() -> io::Result<()> {
    // A 16-sector MBR image containing a FAT12 volume and a deleted root entry.
    let mut seed = [0; 16 * 512];
    seed[450] = 1;
    seed[454] = 1;
    seed[458] = 15;
    seed[510..512].copy_from_slice(&[85, 170]);
    seed[512 + 11..512 + 24].copy_from_slice(&[0, 2, 1, 1, 0, 1, 16, 0, 15, 0, 0xf8, 1, 0]);
    seed[1022..1024].copy_from_slice(&[85, 170]);
    let root = 3 * 512;
    seed[root..root + 11].copy_from_slice(b"\xe5AMPLE  TXT");
    seed[root + 26] = 2;
    seed[root + 28] = 40;
    let mut rng = Rng(0x873e_0045);
    let tmp = tempfile::tempdir()?;
    let image = tmp.path().join("disk.img");
    let cancel = Cancel::default();
    for trial in 0..96 {
        let mut bytes = seed;
        if trial != 0 {
            rng.mutate(&mut bytes[446..512]);
            rng.mutate(&mut bytes[512 + 11..512 + 48]);
            rng.mutate(&mut bytes[root..root + 32]);
        }
        let end = if trial % 3 == 1 {
            rng.below(bytes.len())
        } else {
            bytes.len()
        };
        fs::write(&image, &bytes[..end])?;
        let layout = disk::inspect(&image, 512, trial % 8 == 0, &cancel)?;
        for p in &layout.partitions {
            assert!(p.size > 0 && p.offset.checked_add(p.size).unwrap() <= end as u64);
        }
        let mut visited = 0;
        let result = fat::deleted(&image, 512, &cancel, |f| {
            assert!(f.entry >= 512 && f.entry.checked_add(32).unwrap() <= end as u64);
            assert!(f.size > 0 && f.offset.checked_add(f.size).unwrap() <= end as u64);
            visited += 1;
        });
        if trial == 0 {
            assert_eq!(layout.scheme, "MBR");
            assert_eq!(visited, 1);
            result?;
        } else if let Err(e) = result {
            assert!(matches!(
                e.kind(),
                io::ErrorKind::InvalidInput | io::ErrorKind::UnexpectedEof
            ));
        }
        assert_eq!(fs::read(&image)?, bytes[..end]);
    }
    Ok(())
}

#[test]
fn exhausted_probe_budget_stops_recovery_even_when_salvaging() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let image = tmp.path().join("repeated.img");
    let out = tmp.path().join("recovered");
    // Every incomplete PDF searches for a footer. Together their reads exceed
    // the shared budget while the entire synthetic input stays below 50 KiB.
    fs::write(&image, [AU, &b"%PDF-1.7\n".repeat(5000)].concat())?;
    for partial in [false, true] {
        let opts = Options {
            partial,
            threads: 1,
            formats: vec!["pdf".into(), "au".into()],
            ..Options::default()
        };
        // Use a dry run for salvage to avoid thousands of intentionally partial files.
        let dest = (!partial).then_some(out.as_path());
        let error = run(&image, dest, &opts, &Cancel::default(), |_| {}).unwrap_err();
        assert!(
            error.to_string().contains("probe read budget exceeded"),
            "{error}"
        );
    }
    assert!(!out.join("summary.json").exists());
    let report = verify(&out)?;
    assert!(!report.completed);
    assert_eq!((report.checked, report.failed, report.extra), (1, 0, 0));
    Ok(())
}

fn one_file() -> io::Result<(tempfile::TempDir, std::path::PathBuf)> {
    let tmp = tempfile::tempdir()?;
    let image = tmp.path().join("audio.img");
    let out = tmp.path().join("out");
    fs::write(&image, AU)?;
    let stats = run(
        &image,
        Some(&out),
        &Options::default(),
        &Cancel::default(),
        |_| {},
    )?;
    assert_eq!(stats.files, 1);
    assert!(verify(&out)?.ok());
    Ok((tmp, out))
}

#[test]
fn manifest_requires_complete_bounded_consistent_records() -> io::Result<()> {
    let (_tmp, out) = one_file()?;
    let manifest = out.join("manifest.jsonl");
    let summary = out.join("summary.json");
    let original = fs::read(&manifest)?;
    let finding: Finding = serde_json::from_slice(&original)?;
    let mut bad = vec![original[..original.len() - 1].to_vec(), original.repeat(2)];
    let mut large = vec![b' '; 16_384];
    large.extend(&original);
    bad.push(large);
    for entry in [
        Finding {
            filename: Some("../audio.img".into()),
            ..finding.clone()
        },
        Finding {
            extension: "a/u".into(),
            ..finding.clone()
        },
        Finding {
            size: 0,
            ..finding.clone()
        },
        Finding {
            offset: u64::MAX,
            filename: Some("fffffffffffffffff.au".into()),
            ..finding
        },
    ] {
        let mut line = serde_json::to_vec(&entry)?;
        line.push(b'\n');
        bad.push(line);
    }
    for bytes in bad {
        fs::write(&manifest, bytes)?;
        assert!(verify(&out).is_err());
    }
    fs::write(&manifest, original)?;
    let stats: Stats = serde_json::from_slice(&fs::read(&summary)?)?;
    for inconsistent in [
        Stats {
            total: 1,
            scanned: 1,
            ..stats.clone()
        },
        Stats {
            candidates: 0,
            ..stats.clone()
        },
        Stats {
            rejected: u64::MAX,
            ..stats
        },
    ] {
        fs::write(&summary, serde_json::to_vec(&inconsistent)?)?;
        assert!(!verify(&out)?.completed);
    }
    fs::write(&summary, vec![b' '; 16_385])?;
    assert!(verify(&out).is_err());
    Ok(())
}

#[cfg(unix)]
#[test]
fn verifier_rejects_links_even_to_identical_bytes() -> io::Result<()> {
    for name in ["manifest.jsonl", "summary.json", "f0000000000000000.au"] {
        let (tmp, out) = one_file()?;
        let path = out.join(name);
        let backup = tmp.path().join("original");
        fs::rename(&path, &backup)?;
        std::os::unix::fs::symlink(&backup, &path)?;
        if name.ends_with(".au") {
            assert_eq!(verify(&out)?.failed, 1);
        } else {
            assert!(verify(&out).is_err());
        }
    }
    Ok(())
}

#[test]
fn reject_nonregular_sources_and_models_before_creating_output() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let out = tmp.path().join("out");
    let cancel = Cancel::default();
    let opts = Options::default();
    assert!(run(tmp.path(), Some(&out), &opts, &cancel, |_| {}).is_err());
    assert!(disk::inspect(tmp.path(), 512, false, &cancel).is_err());
    assert!(disk::export(tmp.path(), &out, 0, 1, &cancel).is_err());
    let image = tmp.path().join("empty.img");
    fs::File::create_new(&image)?;
    let bad = Options {
        ai_model: Some(tmp.path().to_owned()),
        ..opts.clone()
    };
    assert!(run(&image, Some(&out), &bad, &cancel, |_| {}).is_err());
    assert!(!out.exists());
    assert_eq!(run(&image, None, &opts, &cancel, |_| {})?.total, 0);
    Ok(())
}

#[test]
fn changes_after_publication_prevent_a_successful_summary() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    for same_length in [false, true] {
        let image = tmp.path().join(format!("{same_length}.img"));
        let out = image.with_extension("out");
        fs::write(&image, AU)?;
        let error = run(
            &image,
            Some(&out),
            &Options::default(),
            &Cancel::default(),
            |event| {
                if let Event::Found(_) = event {
                    let file = fs::OpenOptions::new().write(true).open(&image).unwrap();
                    if same_length {
                        // Force a distinct timestamp even on coarse-grained filesystems.
                        use std::io::Write;
                        use std::time::{Duration, UNIX_EPOCH};
                        (&file).write_all(b"!").unwrap();
                        file.set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000))
                            .unwrap();
                    } else {
                        file.set_len(AU.len() as u64 + 1).unwrap();
                    }
                }
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("source changed"), "{error}");
        assert!(!out.join("summary.json").exists());
        assert!(!verify(&out)?.completed);
    }
    Ok(())
}
