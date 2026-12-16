//! Exercise the public volume API and carver together on an in-memory FAT12 fixture.
use flate2::{Compression, write::GzEncoder};
use rescue::{
    Cancel, Event, Integrity, Options, Stats,
    filesystem::{self, Filesystem},
    run, verify,
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
};

const BASE: usize = 37;
const UNIT: usize = 512;
const ROOT: usize = BASE + 3 * UNIT;
const END: usize = BASE + 12 * UNIT;
const AU: &[u8] = b".snd\0\0\0\x18\0\0\0\x04\0\0\0\x02\0\0\x1f\x40\0\0\0\x01abcd";

fn cluster(n: usize) -> usize {
    ROOT + (n - 1) * UNIT
}

// Fill one 12-bit FAT link without changing its neighbor.
fn mark(bytes: &mut [u8], copy: usize, n: usize, used: bool) {
    let at = BASE + copy * UNIT + n * 3 / 2;
    let field = &mut bytes[at..at + 2];
    let mask = 0xfff << (4 * (n % 2));
    let value = u16::from_le_bytes([field[0], field[1]]);
    field.copy_from_slice(&if used { value | mask } else { value & !mask }.to_le_bytes());
}

fn image() -> Vec<u8> {
    // Free runs are clusters 3, 5, and 7–9. The mirrors disagree about 4.
    let mut b = vec![0; END + UNIT];
    b[BASE + 11..BASE + 24].copy_from_slice(&[0, 2, 1, 1, 0, 2, 16, 0, 12, 0, 0xf8, 1, 0]);
    b[BASE + 510..BASE + 512].copy_from_slice(&[0x55, 0xaa]);
    for copy in [1, 2] {
        let at = BASE + copy * UNIT;
        b[at..at + 3].copy_from_slice(&[0xf8, 255, 255]);
        mark(&mut b, copy, 2, true);
        mark(&mut b, copy, 6, true);
    }
    mark(&mut b, 2, 4, true);
    b[ROOT..ROOT + 11].copy_from_slice(b"\xe5/..\\A\x1b TXT");
    b[ROOT + 11] = 32;
    b[ROOT + 26] = 3;
    b[ROOT + 28] = AU.len() as u8;
    for at in [
        0,
        cluster(2),
        cluster(3),
        cluster(4),
        cluster(5),
        cluster(6),
        cluster(7),
        END,
    ] {
        b[at..at + AU.len()].copy_from_slice(AU);
    }
    b
}

fn options(key: &str) -> Options {
    Options {
        offset: BASE as u64,
        unallocated: true,
        formats: vec![key.into()],
        threads: 2,
        chunk_size: 127,
        ..Options::default()
    }
}

#[test]
fn scans_use_one_open_image_even_when_the_path_changes() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("image");
    let original = image();
    fs::write(&path, &original)?;
    let mut other = original.clone();
    for copy in [1, 2] {
        mark(&mut other, copy, 2, false);
        mark(&mut other, copy, 3, true);
    }
    let mut changed = false;
    let mut offsets = vec![];
    run(
        &path,
        None,
        &options("au"),
        &Cancel::default(),
        |event| match event {
            Event::Progress(_) if !changed => {
                // This happens after opening the content reader, before consulting the FAT.
                fs::rename(&path, dir.path().join("original")).unwrap();
                fs::write(&path, &other).unwrap();
                changed = true;
            }
            Event::Found(f) => offsets.push(f.offset as usize),
            _ => (),
        },
    )?;
    assert!(changed);
    assert_eq!(offsets, [cluster(3), cluster(5), cluster(7)]);
    assert_eq!(fs::read(dir.path().join("original"))?, original);
    assert_eq!(fs::read(&path)?, other);
    Ok(())
}

#[test]
fn estimated_tails_stop_at_each_free_run_and_the_requested_end() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("image");
    let sig = dir.path().join("custom.sig");
    fs::write(&sig, "testclip 0 \".snd\"\n")?;
    let bytes = image();
    fs::write(&path, &bytes)?;
    let cutoff = cluster(7) + 13;
    for (threads, chunk_size) in [(1, 1), (3, 47), (2, 2048)] {
        let opts = Options {
            length: Some((cutoff - BASE) as u64),
            signature_file: Some(sig.clone()),
            threads,
            chunk_size,
            ..options("testclip")
        };
        let out = dir.path().join(format!("out-{threads}"));
        let mut files = vec![];
        let stats = run(&path, Some(&out), &opts, &Cancel::default(), |e| {
            if let Event::Found(f) = e {
                assert_eq!(f.integrity, Integrity::Estimated);
                let at = f.offset as usize;
                let n = f.size as usize;
                files.push((at, n));
                assert_eq!(
                    fs::read(out.join(f.filename.unwrap())).unwrap(),
                    &bytes[at..at + n]
                );
            }
        })?;
        assert_eq!(
            files,
            [(cluster(3), UNIT), (cluster(5), UNIT), (cluster(7), 13)]
        );
        assert_eq!(stats.scanned, (cutoff - BASE) as u64);
        assert_eq!(stats.skipped_allocated, (7 * UNIT) as u64);
        assert_eq!(stats.files + stats.rejected, stats.candidates);
        assert!(verify(&out)?.ok());
        let summary = out.join("summary.json");
        let invalid = Stats {
            skipped_allocated: stats.total + 1,
            ..stats
        };
        fs::write(summary, serde_json::to_vec(&invalid)?)?;
        assert!(!verify(&out)?.completed);
    }
    Ok(())
}

#[test]
fn fragment_search_never_joins_across_disputed_space() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("image");
    let mut bytes = image();
    for first in [3, 7] {
        let mut encoder = GzEncoder::new(vec![], Compression::none());
        encoder.write_all(&vec![first as u8; 700 + first])?;
        let compressed = encoder.finish()?;
        let tail = &compressed[UNIT..];
        bytes[cluster(first)..cluster(first + 1)].copy_from_slice(&compressed[..UNIT]);
        bytes[cluster(first + 2)..cluster(first + 2) + tail.len()].copy_from_slice(tail);
    }
    fs::write(&path, &bytes)?;
    for (unallocated, expected) in [(false, vec![3, 7]), (true, vec![7])] {
        let opts = Options {
            fragments: true,
            unallocated,
            ..options("gz")
        };
        let mut offsets = vec![];
        let stats = run(&path, None, &opts, &Cancel::default(), |e| {
            if let Event::Found(f) = e {
                offsets.push(f.offset as usize);
                assert_eq!(f.integrity, Integrity::Checksum);
                assert_eq!(f.fragments.len(), 2);
                assert_eq!(f.fragments[1].offset, f.offset + 2 * UNIT as u64);
            }
        })?;
        assert_eq!(
            offsets,
            expected.into_iter().map(cluster).collect::<Vec<_>>()
        );
        assert_eq!(stats.fragmented, stats.files);
    }
    Ok(())
}

#[test]
fn metadata_paths_are_display_only_and_export_rechecks_both_mirrors() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("image");
    let out = dir.path().join("chosen");
    let mut bytes = image();
    fs::write(&path, &bytes)?;
    let cancel = Cancel::default();
    let mut files = vec![];
    filesystem::list(&path, BASE as u64, &cancel, |entry| files.push(entry))?;
    assert_eq!(files.len(), 1);
    let f = &files[0];
    assert!(f.deleted && f.recoverable && !f.directory);
    assert_eq!(f.filesystem, Filesystem::Fat);
    assert_eq!(f.id, ROOT as u64);
    assert!(!f.path[1..].contains(['/', '\\']));
    assert!(!f.path.contains(char::is_control));
    let export = |id, dst| filesystem::recover(&path, BASE as u64, id, dst, &cancel);
    assert!(export(f.id, &path).is_err());
    assert_eq!(fs::read(&path)?, bytes);
    for id in [0, f.id + 1, u64::MAX] {
        assert!(export(id, &out).is_err());
    }
    mark(&mut bytes, 2, 3, true);
    fs::write(&path, &bytes)?;
    assert!(export(f.id, &out).is_err());
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    mark(&mut bytes, 2, 3, false);
    fs::write(&path, &bytes)?;
    assert_eq!(export(f.id, &out)?, format!("{:x}", Sha256::digest(AU)));
    assert_eq!(fs::read(&out)?, AU);
    fs::write(&out, b"keep")?;
    assert_eq!(
        export(f.id, &out).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(&out)?, b"keep");
    cancel.cancel();
    assert!(export(f.id, &dir.path().join("cancelled")).is_err());
    assert_eq!(fs::read_dir(dir.path())?.count(), 2);
    Ok(())
}

#[test]
fn range_failures_cancel_and_truncation_stop_before_publication() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("image");
    let bytes = image();
    fs::write(&path, &bytes)?;
    let cancel = Cancel::default();
    let mut seen = vec![];
    let err = filesystem::free_ranges(&path, BASE as u64, &cancel, |at, len| {
        seen.push((at as usize, len as usize));
        Err(io::Error::other("visitor stopped"))
    })
    .unwrap_err();
    assert_eq!(err.to_string(), "visitor stopped");
    assert_eq!(seen, [(cluster(3), UNIT)]);
    assert!(
        filesystem::free_ranges(&path, BASE as u64, &cancel, |_, _| {
            cancel.cancel();
            Ok(())
        })
        .is_err()
    );
    let cancel = Cancel::default();
    for end in [0, BASE, BASE + 511, ROOT, END - 1] {
        fs::write(&path, &bytes[..end])?;
        for base in [BASE as u64, u64::MAX] {
            assert!(filesystem::free_ranges(&path, base, &cancel, |_, _| panic!()).is_err());
            assert!(filesystem::list(&path, base, &cancel, |_| panic!()).is_err());
            assert!(
                filesystem::recover(&path, base, ROOT as u64, &dir.path().join("out"), &cancel)
                    .is_err()
            );
        }
        assert_eq!(fs::read(&path)?, &bytes[..end]);
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    }
    Ok(())
}

#[test]
fn every_fat12_cluster_must_be_free_in_both_copies() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("image");
    let mut bytes = image();
    let cancel = Cancel::default();
    // Exercise both nibbles of each packed pair and every run length.
    for bits in 0..=u8::MAX {
        let mirror = if bits.is_multiple_of(2) {
            bits
        } else {
            bits.rotate_left(3)
        };
        let mut expected = vec![];
        for i in 0..8 {
            mark(&mut bytes, 1, i + 2, bits & (1 << i) != 0);
            mark(&mut bytes, 2, i + 2, mirror & (1 << i) != 0);
            if (bits | mirror) & (1 << i) == 0 {
                expected.push(cluster(i + 2));
            }
        }
        fs::write(&path, &bytes)?;
        let mut free = vec![];
        let mut previous_end = 0;
        filesystem::free_ranges(&path, BASE as u64, &cancel, |at, len| {
            assert!(at > previous_end);
            assert!(len > 0 && len.is_multiple_of(UNIT as u64));
            let end = at.checked_add(len).unwrap();
            assert!(end <= END as u64);
            free.extend((at as usize..end as usize).step_by(UNIT));
            previous_end = end;
            Ok(())
        })?;
        assert_eq!(free, expected);
    }
    Ok(())
}

#[test]
fn cancelled_free_space_scan_preserves_only_the_committed_prefix() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("image");
    let out = dir.path().join("out");
    let bytes = image();
    fs::write(&path, &bytes)?;
    let cancel = Cancel::default();
    let stats = run(&path, Some(&out), &options("au"), &cancel, |e| {
        if let Event::Found(f) = e {
            assert_eq!(f.offset as usize, cluster(3));
            cancel.cancel();
        }
    })?;
    assert!(stats.cancelled);
    assert_eq!((stats.files, stats.bytes), (1, AU.len() as u64));
    let result = verify(&out)?;
    assert!(!result.completed);
    assert_eq!((result.checked, result.failed, result.extra), (1, 0, 0));
    assert_eq!(fs::read(&path)?, bytes);
    Ok(())
}

#[test]
fn signed_ntfs_geometry_is_detected_but_untrusted_without_a_valid_mft() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("image");
    let cancel = Cancel::default();
    let mut bytes = vec![0; BASE + 1024 * UNIT];
    let boot = &mut bytes[BASE..];
    boot[3..11].copy_from_slice(b"NTFS    ");
    boot[11..13].copy_from_slice(&512u16.to_le_bytes());
    boot[13] = (-8i8) as u8; // 256 sectors per cluster.
    boot[40..48].copy_from_slice(&1023u64.to_le_bytes());
    boot[48] = 1;
    boot[56] = 2;
    boot[64] = (-10i8) as u8;
    boot[510..512].copy_from_slice(&[0x55, 0xaa]);
    fs::write(&path, &bytes)?;
    assert_eq!(
        filesystem::detect(&path, BASE as u64, &cancel)?,
        Filesystem::Ntfs
    );
    assert!(filesystem::free_ranges(&path, BASE as u64, &cancel, |_, _| panic!()).is_err());
    assert!(
        run(&path, None, &options("au"), &cancel, |e| assert!(
            !matches!(e, Event::Found(_))
        ))
        .is_err()
    );
    Ok(())
}
