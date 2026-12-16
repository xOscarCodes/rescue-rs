use rescue::{
    Cancel, Event, Integrity, Options,
    fatvol::unformat::{self, Entry},
    verify,
};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, io, path::Path, process::Command};

fn put16(b: &mut [u8], at: usize, n: usize) {
    b[at..at + 2].copy_from_slice(&(n as u16).to_le_bytes());
}
fn put32(b: &mut [u8], at: usize, n: usize) {
    b[at..at + 4].copy_from_slice(&(n as u32).to_le_bytes());
}
fn slot(d: &mut [u8], at: usize, name: &[u8; 11], attr: u8, cluster: usize, size: usize) {
    d[at..at + 32].fill(0);
    d[at..at + 11].copy_from_slice(name);
    d[at + 11] = attr;
    put16(d, at + 20, cluster >> 16);
    put16(d, at + 26, cluster);
    put32(d, at + 28, size);
}
fn dots(d: &mut [u8], at: usize, cluster: usize, parent: usize) {
    slot(d, at, b".          ", 16, cluster, 0);
    slot(d, at + 32, b"..         ", 16, parent, 0);
}
fn fixture(ss: usize) -> Vec<u8> {
    // Lost FAT and root. The data area begins at sector 8, with two
    // sectors per cluster. Directories 3 and 6 survive. File starts at 8.
    let mut d = vec![0; ss * 128];
    dots(&mut d, 10 * ss, 3, 0);
    dots(&mut d, 16 * ss, 6, 3);
    slot(&mut d, 10 * ss + 64, b"CHILD      ", 16, 6, 0);
    slot(&mut d, 16 * ss + 64, b"TEST    BIN", 32, 8, 2 * ss + 5);
    d[20 * ss..22 * ss + 5].fill(0x5a);
    d[22 * ss + 5..24 * ss].fill(0xaa);
    d
}
fn list(src: &Path, base: u64, len: u64, ss: u32) -> io::Result<Vec<Entry>> {
    let mut results = Vec::new();
    unformat::list(src, base, len, ss, &Cancel::default(), |e| results.push(e))?;
    Ok(results)
}

#[test]
fn lost_root_and_tables_nonzero_offset_no_slack_or_clobber() -> io::Result<()> {
    for ss in [512, 1024, 2048, 4096] {
        let dir = tempfile::tempdir()?;
        let src = dir.path().join("image");
        let dst = dir.path().join("data");
        let volume = fixture(ss);
        let mut disk = vec![0x33; 3 * ss];
        disk.extend_from_slice(&volume);
        disk.extend_from_slice(&[0x99; 77]);
        fs::write(&src, &disk)?;
        let base = 3 * ss as u64;
        let len = volume.len() as u64;
        let results = list(&src, base, len, ss as u32)?;
        assert_eq!(results.len(), 1);
        let e = &results[0];
        assert_eq!(e.path, "/inode_6/TEST.BIN");
        assert_eq!(e.id, base + (16 * ss + 64) as u64);
        assert_eq!(e.offset, base + (20 * ss) as u64);
        assert_eq!(e.size, (2 * ss + 5) as u64);
        assert_eq!(e.cluster_size, (2 * ss) as u64);
        assert!(e.estimated);
        let cancel = Cancel::default();
        let save = |id| unformat::recover(&src, base, len, ss as u32, id, &dst, &cancel);
        assert!(save(e.id + 32).is_err());
        assert!(!dst.exists());
        let digest = save(e.id)?;
        let expected = vec![0x5a; 2 * ss + 5];
        assert_eq!(digest, format!("{:x}", Sha256::digest(&expected)));
        assert_eq!(fs::read(&dst)?, expected);
        assert_eq!(save(e.id).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert!(unformat::recover(&src, base, len, ss as u32, e.id, &src, &cancel).is_err());
        assert!(fs::read(&src)? == disk);
        assert_eq!(fs::read_dir(dir.path())?.count(), 2);
    }
    Ok(())
}

#[test]
fn skips_reused_ambiguous_deleted_and_out_of_volume_runs() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("image");
    let mut d = fixture(512);
    let len = d.len() as u64;
    let child = 16 * 512;
    slot(&mut d, child + 96, b"ALIAS   BIN", 32, 9, 2);
    slot(&mut d, child + 128, b"DOTS    BIN", 32, 3, 5);
    slot(&mut d, child + 160, b"\xe5OST    BIN", 32, 11, 5);
    slot(&mut d, child + 192, b"OUTSIDE BIN", 32, 61, 1025);
    fs::write(&src, &d)?;
    assert!(list(&src, 0, len, 512)?.is_empty());
    // A quick format left fresh FAT12 tables. Any allocated or disputed
    // cluster in the old file's estimate excludes the whole file.
    let mut d = fixture(512);
    d[..11].copy_from_slice(b"\xeb\x3c\x90TESTFAT ");
    put16(&mut d, 11, 512);
    d[13] = 2;
    put16(&mut d, 14, 2);
    d[16] = 2;
    put16(&mut d, 17, 64);
    put16(&mut d, 19, 128);
    d[21] = 0xf8;
    put16(&mut d, 22, 1);
    d[510..512].copy_from_slice(&[0x55, 0xaa]);
    for at in [2 * 512, 3 * 512] {
        d[at..at + 3].copy_from_slice(&[0xf8, 0xff, 0xff]);
    }
    fs::write(&src, &d)?;
    let id = list(&src, 0, len, 512)?[0].id;
    for at in [2 * 512, 3 * 512] {
        put16(&mut d, at + 13, 0xfff0);
        fs::write(&src, &d)?;
        assert!(list(&src, 0, len, 512)?.is_empty());
        let dst = dir.path().join("refused");
        assert!(unformat::recover(&src, 0, len, 512, id, &dst, &Cancel::default()).is_err());
        assert!(!dst.exists());
        // The two-cluster file still conflicts with a shorter estimate
        // starting at the same free cluster, even if its tail is allocated.
        slot(&mut d, child + 96, b"ALIAS   BIN", 32, 8, 2);
        fs::write(&src, &d)?;
        assert!(list(&src, 0, len, 512)?.is_empty());
        d[child + 96] = 0;
    }
    Ok(())
}

#[test]
fn rejects_inconsistent_geometry_invalid_ranges_and_cancellation() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("image");
    let mut d = fixture(512);
    let len = d.len() as u64;
    fs::write(&src, &d)?;
    for (base, length, sector) in [
        (0, len, 0),
        (0, len, 256),
        (512, len, 512),
        (1, len - 1, 512),
        (u64::MAX - 511, len, 512),
    ] {
        assert!(list(&src, base, length, sector).is_err());
    }
    let cancel = Cancel::default();
    cancel.cancel();
    assert!(unformat::list(&src, 0, len, 512, &cancel, |_| panic!()).is_err());
    d[16 * 512 + 32] = 0;
    fs::write(&src, &d)?;
    assert!(list(&src, 0, len, 512).is_err());
    dots(&mut d, 16 * 512, 6, 3);
    dots(&mut d, 40 * 512, 3, 0);
    dots(&mut d, 43 * 512, 6, 3);
    fs::write(&src, &d)?;
    assert!(list(&src, 0, len, 512).is_err());
    let mut d = fixture(512);
    d[512..520].copy_from_slice(b"EFI PART");
    fs::write(&src, &d)?;
    assert!(list(&src, 0, len, 512).is_err());
    Ok(())
}

fn check(cmd: &mut Command) -> io::Result<()> {
    let output = cmd.output()?;
    assert!(output.status.success(), "{cmd:?} {output:?}");
    Ok(())
}
const VOLUMES: [(u8, u64); 3] = [(12, 1440 << 10), (16, 32 << 20), (32, 64 << 20)];

fn format_volume(src: &Path, bits: u8) -> io::Result<()> {
    check(
        Command::new("mkfs.fat")
            .args(["-F", &bits.to_string()])
            .arg(src),
    )
}

fn copy_into(src: &Path, data: &Path, name: &str) -> io::Result<()> {
    check(Command::new("mcopy").arg("-i").arg(src).arg(data).arg(name))
}

fn populate(src: &Path, bits: u8, len: u64, data: &Path) -> io::Result<Vec<u8>> {
    fs::File::create_new(src)?.set_len(len)?;
    format_volume(src, bits)?;
    check(
        Command::new("mmd")
            .arg("-i")
            .arg(src)
            .args(["::A", "::A/B"]),
    )?;
    let payload = (0..42000).map(|x| (x % 251) as u8).collect::<Vec<_>>();
    fs::write(data, &payload)?;
    copy_into(src, data, "::A/B/Family history.bin")?;
    Ok(payload)
}

#[test]
#[ignore = "requires mkfs.fat, mmd and mcopy"]
fn native_quick_format() -> io::Result<()> {
    for (bits, len) in VOLUMES {
        let dir = tempfile::tempdir()?;
        let src = dir.path().join("image");
        let data = dir.path().join("before");
        let dst = dir.path().join("after");
        let payload = populate(&src, bits, len, &data)?;
        assert!(list(&src, 0, len, 512).is_err());
        format_volume(&src, bits)?;
        let entries = list(&src, 0, len, 512)?;
        assert_eq!(entries.len(), 1);
        let e = &entries[0];
        assert!(e.path.ends_with("/Family history.bin"));
        assert!(e.estimated);
        eprintln!("FAT{bits} {e:?}");
        unformat::recover(&src, 0, len, 512, e.id, &dst, &Cancel::default())?;
        assert_eq!(fs::read(&dst)?, payload);
        copy_into(&src, &data, "::NEW.BIN")?;
        assert!(list(&src, 0, len, 512).is_err());
    }
    Ok(())
}

fn compare_photorec(
    src: &Path,
    scope: &str,
    expected: &BTreeMap<String, Vec<u8>>,
    cluster_size: u64,
) -> io::Result<()> {
    let exe = Path::new(&std::env::var_os("REFERENCE_BIN").expect("set REFERENCE_BIN"))
        .join("photorec")
        .canonicalize()?;
    assert!(src.symlink_metadata()?.is_file());
    // PhotoRec appends to its log. Isolate each run, including HOME and session files.
    let run = tempfile::tempdir()?;
    // Keep the subsequent carving pass deterministic. The unformat pass
    // independently infers its cluster size from the surviving directories.
    let script = format!(
        "partition_none,blocksize,512,fileopt,everything,disable,bmp,enable,{scope},search,status=unformat"
    );
    check(
        Command::new(exe)
            .current_dir(run.path())
            .env("HOME", run.path())
            .args(["/log", "/d", "recovered", "/cmd"])
            .arg(src.canonicalize()?)
            .arg(script),
    )?;
    let log = fs::read_to_string(run.path().join("photorec.log"))?;
    assert!(
        log.contains("Pass 0 (blocksize=512) STATUS_UNFORMAT"),
        "{log}"
    );
    assert!(log.contains("PhotoRec exited normally."), "{log}");
    if expected.is_empty() {
        assert!(log.contains("Can't find FAT cluster size"), "{log}");
    } else {
        let selected = format!("Selected: sectors_per_cluster={},", cluster_size / 512);
        assert!(log.contains(&selected), "{log}");
    }
    // Compare actual files, not the total logged after the later carving passes.
    let mut paths = Vec::new();
    let out = run.path().join("recovered.1");
    assert!(!run.path().join("recovered.2").exists(), "{log}");
    for dir in fs::read_dir(&out)? {
        let dir = dir?;
        if dir.file_name() == "report.xml" {
            continue;
        }
        assert!(
            dir.file_type()?.is_dir(),
            "unexpected carving output {dir:?}"
        );
        for file in fs::read_dir(dir.path())? {
            let file = file?;
            let path = format!(
                "/{}/{}",
                dir.file_name().to_string_lossy(),
                file.file_name().to_string_lossy()
            );
            assert!(
                log.contains(&format!("fat_copy_file recovered.1{path}")),
                "{log}"
            );
            let bytes = fs::read(file.path())?;
            assert!(
                expected.get(&path) == Some(&bytes),
                "{scope} unexpected {path} ({} bytes)\n{log}",
                bytes.len()
            );
            paths.push(path);
        }
    }
    paths.sort();
    assert!(
        paths.iter().eq(expected.keys()),
        "{scope} {paths:?} vs {:?}\n{log}",
        expected.keys()
    );
    Ok(())
}

#[test]
#[ignore = "requires mkfs.fat, mmd, mcopy and a pinned noninteractive PhotoRec in REFERENCE_BIN"]
fn pinned_photorec_unformat() -> io::Result<()> {
    for (bits, len) in VOLUMES {
        let dir = tempfile::tempdir()?;
        let src = dir.path().join("volume.img");
        let data = dir.path().join("before");
        let payload = populate(&src, bits, len, &data)?;
        let short = b"abcde\n".to_vec();
        fs::write(&data, &short)?;
        copy_into(&src, &data, "::A/SHORT.TXT")?;

        // The FAT32 root takes cluster 2. On FAT12 and FAT16 it is outside the heap.
        let parent = if bits == 32 { 3 } else { 2 };
        let expected = BTreeMap::from([
            (format!("/inode_{parent}/SHORT.TXT"), short),
            (format!("/inode_{}/Family history.bin", parent + 1), payload),
        ]);
        let mut boot = [0; 512];
        io::Read::read_exact(&mut fs::File::open(&src)?, &mut boot)?;
        let cluster_size = u64::from(boot[13]) * 512;
        // Whole-space PhotoRec also copies allocated files. Rust requires free space.
        let err = list(&src, 0, len, 512).unwrap_err();
        assert!(
            err.to_string()
                .contains("need two surviving FAT directories"),
            "{err}"
        );
        let options = |scope: &str| Options {
            length: Some(len),
            unallocated: scope == "freespace",
            formats: vec!["bmp".into()],
            alignment: Some(512),
            ..Options::default()
        };
        let cancel = Cancel::default();
        let empty = BTreeMap::new();
        for (scope, reference) in [("freespace", &empty), ("wholespace", &expected)] {
            let dst = dir.path().join(scope);
            let err =
                unformat::run(&src, Some(&dst), &options(scope), 512, &cancel, |_| {}).unwrap_err();
            assert!(
                err.to_string()
                    .contains("need two surviving FAT directories")
            );
            assert!(!dst.exists());
            compare_photorec(&src, scope, reference, cluster_size)?;
        }
        eprintln!("FAT{bits} intact: Rust refused, PhotoRec freespace 0, wholespace 2");

        format_volume(&src, bits)?;
        let entries: BTreeMap<_, _> = list(&src, 0, len, 512)?
            .into_iter()
            .map(|e| (e.offset, e))
            .collect();
        assert_eq!(entries.len(), expected.len());
        for scope in ["freespace", "wholespace"] {
            let dst = dir.path().join(scope);
            let mut findings = Vec::new();
            let stats = unformat::run(&src, Some(&dst), &options(scope), 512, &cancel, |event| {
                if let Event::Found(f) = event {
                    findings.push(f);
                }
            })?;
            assert!(verify(&dst)?.ok());
            assert_eq!((stats.files, stats.bytes), (2, 42006));
            let mut recovered = BTreeMap::new();
            for f in findings {
                let e = &entries[&f.offset];
                assert!(e.estimated);
                assert_eq!(e.cluster_size, cluster_size);
                assert_eq!(f.integrity, Integrity::Estimated);
                assert_eq!(f.size, e.size);
                let bytes = fs::read(dst.join(f.filename.unwrap()))?;
                assert_eq!(e.size, bytes.len() as u64);
                assert_eq!(f.sha256.unwrap(), format!("{:x}", Sha256::digest(&bytes)));
                assert!(
                    expected.get(&e.path) == Some(&bytes),
                    "FAT{bits} unexpected {e:?}"
                );
                assert!(recovered.insert(e.path.clone(), bytes).is_none());
            }
            assert!(
                recovered.keys().eq(expected.keys()),
                "FAT{bits} {:?}",
                recovered.keys()
            );
            compare_photorec(&src, scope, &recovered, cluster_size)?;
            eprintln!(
                "FAT{bits} quick format: Rust and PhotoRec {scope} matched 2 files, 42006 bytes, cluster {cluster_size}"
            );
        }
    }
    Ok(())
}

fn batch_fixture() -> Vec<u8> {
    let mut disk = fixture(512);
    // A reserved device name and an executable extension must not reach
    // the destination. The second directory record points at earlier data.
    slot(&mut disk, 16 * 512 + 96, b"CON     EXE", 32, 7, 3);
    disk[18 * 512..18 * 512 + 3].copy_from_slice(b"abc");
    disk
}

fn batch_options() -> Options {
    Options {
        length: Some(128 * 512),
        max_files: 2,
        max_file_size: 1029,
        max_output_bytes: 1032,
        ..Options::default()
    }
}

#[test]
fn dry_run_then_export_verifiable_estimates_in_data_order() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk");
    let dst = dir.path().join("out");
    let cancel = Cancel::default();
    let mut disk = vec![0x33; 3 * 512];
    disk.extend(batch_fixture());
    disk.extend_from_slice(&[7; 77]);
    fs::write(&src, &disk)?;
    let opts = Options {
        offset: 3 * 512,
        ..batch_options()
    };
    for output in [None, Some(dst.as_path())] {
        let mut files = Vec::new();
        let stats = unformat::run(&src, output, &opts, 512, &cancel, |event| {
            if let Event::Found(f) = event {
                files.push(f)
            }
        })?;
        assert_eq!(
            (stats.range_offset, stats.total, stats.scanned),
            (1536, 65536, 65536)
        );
        assert_eq!((stats.files, stats.candidates, stats.bytes), (2, 2, 1032));
        assert_eq!(files.len(), 2);
        for (f, offset, bytes) in [
            (&files[0], 21 * 512, b"abc".to_vec()),
            (&files[1], 23 * 512, vec![0x5a; 1029]),
        ] {
            assert_eq!((f.offset, f.size), (offset, bytes.len() as u64));
            assert_eq!(f.integrity, Integrity::Estimated);
            assert_eq!(f.extension, "bin");
            assert!(f.fragments.is_empty());
            if let Some(folder) = output {
                let name = format!("f{offset:016x}.estimated.bin");
                assert_eq!(f.filename.as_ref(), Some(&name));
                assert_eq!(f.sha256, Some(format!("{:x}", Sha256::digest(&bytes))));
                assert_eq!(fs::read(folder.join(name))?, bytes);
            } else {
                assert!(f.filename.is_none() && f.sha256.is_none());
                assert_eq!(fs::read_dir(dir.path())?.count(), 1);
            }
        }
    }
    assert!(verify(&dst)?.ok());
    for collision in [&src, &dst] {
        let err = unformat::run(&src, Some(collision), &opts, 512, &cancel, |_| {}).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    }
    #[cfg(unix)]
    {
        let link = dir.path().join("dangling");
        let target = dir.path().join("missing");
        std::os::unix::fs::symlink(&target, &link)?;
        assert!(unformat::run(&src, Some(&link), &opts, 512, &cancel, |_| {}).is_err());
        assert!(link.is_symlink() && !target.exists());
    }
    assert_eq!(fs::read(&src)?, disk);
    assert!(verify(&dst)?.ok());
    fs::write(dst.join("f0000000000002a00.estimated.bin"), b"bad")?;
    assert_eq!(verify(&dst)?.failed, 1);
    Ok(())
}

#[test]
fn quota_and_selection_errors_precede_publication() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk");
    let dst = dir.path().join("out");
    fs::write(&src, batch_fixture())?;
    for (opts, cause) in [
        (
            Options {
                max_files: 1,
                ..batch_options()
            },
            "max_files",
        ),
        (
            Options {
                max_output_bytes: 1031,
                ..batch_options()
            },
            "max_output_bytes",
        ),
        (
            Options {
                max_file_size: 1028,
                ..batch_options()
            },
            "max_file_size",
        ),
        (
            Options {
                length: None,
                ..batch_options()
            },
            "exact volume",
        ),
        (
            Options {
                offset: 512,
                ..batch_options()
            },
            "outside image",
        ),
        (
            Options {
                unallocated: true,
                ..batch_options()
            },
            "current FAT",
        ),
    ] {
        for output in [None, Some(dst.as_path())] {
            let err = unformat::run(&src, output, &opts, 512, &Cancel::default(), |e| {
                assert!(matches!(e, Event::Progress(_)));
            })
            .unwrap_err();
            assert!(err.to_string().contains(cause), "{err}");
            assert!(!dst.exists());
        }
    }
    Ok(())
}

#[test]
fn cancelled_run_keeps_only_finished_files_and_no_success_summary() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk");
    let dst = dir.path().join("out");
    fs::write(&src, batch_fixture())?;
    let cancel = Cancel::default();
    cancel.cancel();
    let stats = unformat::run(&src, Some(&dst), &batch_options(), 512, &cancel, |_| {})?;
    assert!(stats.cancelled && !dst.exists());
    let cancel = Cancel::default();
    let mut last = None;
    let stats = unformat::run(
        &src,
        Some(&dst),
        &batch_options(),
        512,
        &cancel,
        |e| match e {
            Event::Found(_) => cancel.cancel(),
            Event::Progress(s) => last = Some(s),
        },
    )?;
    assert!(stats.cancelled && last.unwrap().cancelled);
    assert_eq!((stats.files, stats.bytes), (1, 3));
    let result = verify(&dst)?;
    assert_eq!((result.checked, result.failed, result.extra), (1, 0, 0));
    assert!(!result.completed);
    Ok(())
}

#[test]
fn snapshot_stays_pinned_and_detects_in_place_changes() -> io::Result<()> {
    for replace in [true, false] {
        let dir = tempfile::tempdir()?;
        let src = dir.path().join("disk");
        let dst = dir.path().join("out");
        fs::write(&src, batch_fixture())?;
        let mut count = 0;
        let result = unformat::run(
            &src,
            Some(&dst),
            &batch_options(),
            512,
            &Cancel::default(),
            |e| {
                if let Event::Found(_) = e {
                    count += 1;
                    if count == 1 {
                        if replace {
                            fs::rename(&src, dir.path().join("original")).unwrap();
                        }
                        fs::write(&src, [0; 512]).unwrap();
                    }
                }
            },
        );
        if replace {
            assert_eq!(result?.files, 2);
            assert!(verify(&dst)?.ok());
            assert_eq!(
                fs::read(dst.join("f0000000000002800.estimated.bin"))?,
                vec![0x5a; 1029]
            );
        } else {
            assert!(result.unwrap_err().to_string().contains("source changed"));
            assert_eq!(count, 1);
            assert!(!dst.join("summary.json").exists());
            assert!(!verify(&dst)?.completed);
        }
    }
    Ok(())
}

#[test]
fn compressed_image_respects_resolved_scope_and_identity() -> io::Result<()> {
    use ewf_image::{EwfWriter, WriteCompression, WriteFormat, WriteOptions};
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("source.E01");
    let dst = dir.path().join("out");
    let mut writer = EwfWriter::create(
        &src,
        WriteOptions {
            format: WriteFormat::Ewf1Physical,
            compression: WriteCompression::Zlib,
            ..WriteOptions::default()
        },
    )
    .map_err(io::Error::other)?;
    writer
        .write_all(&batch_fixture())
        .map_err(io::Error::other)?;
    writer.finish().map_err(io::Error::other)?;
    let original = fs::read(&src)?;
    let cancel = Cancel::default();
    let opts = rescue::photorec_cmd::parse("partition_none,search")?.resolve(&src, 512, &cancel)?;
    assert!(opts.scope.is_some());
    let short = Options {
        length: Some(127 * 512),
        ..opts.clone()
    };
    assert!(unformat::run(&src, Some(&dst), &short, 512, &cancel, |_| {}).is_err());
    let raw = dir.path().join("raw");
    fs::write(&raw, batch_fixture())?;
    assert!(unformat::run(&raw, Some(&dst), &opts, 512, &cancel, |_| {}).is_err());
    assert!(!dst.exists());
    let stats = unformat::run(&src, Some(&dst), &opts, 512, &cancel, |_| {})?;
    assert_eq!((stats.files, stats.bytes), (2, 1032));
    assert!(verify(&dst)?.ok());
    assert_eq!(fs::read(&src)?, original);
    Ok(())
}
