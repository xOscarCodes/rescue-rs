#![no_main]

use libfuzzer_sys::fuzz_target;
use rescue::{Cancel, Event, Options, disk, fat, filesystem, run};
use std::io::{self, Write};

fuzz_target!(|data: &[u8]| {
    if data.len() > 32 * 1024 {
        return;
    }
    let mut image = tempfile::NamedTempFile::new().unwrap();
    image.write_all(data).unwrap();
    let size = data.len() as u64;
    let cancel = Cancel::default();
    if let Ok(script) = std::str::from_utf8(data) {
        let _ = rescue::photorec_cmd::parse(script);
        let _ = rescue::testdisk_cmd::parse(script);
    }
    let opts = Options {
        threads: 1,
        chunk_size: 1024,
        alignment: (size % 11 == 3).then_some(512),
        partial: true,
        extended: true,
        photorec_compat: size.is_multiple_of(2),
        tar_blocking_factor: Some(20),
        fragments: true,
        fragment_pass: size % 22 == 3,
        paranoid_no: size % 22 == 14,
        embedded: true,
        ..Options::default()
    };
    let (mut count, mut bytes, mut last) = (0, 0, None);
    let result = run(image.path(), None, &opts, &cancel, |event| {
        if let Event::Found(f) = event {
            assert!(last.is_none_or(|prev| prev < f.offset));
            assert!(f.size > 0 && f.size <= size);
            if let Some(alignment) = opts.alignment {
                assert_eq!(f.offset % u64::from(alignment), 0);
            }
            if f.fragments.is_empty() {
                assert!(f.offset.checked_add(f.size).unwrap() <= size);
            } else {
                assert!((2..=128).contains(&f.fragments.len()));
                assert_eq!(f.fragments[0].offset, f.offset);
                assert_eq!(f.fragments.iter().map(|r| r.size).sum::<u64>(), f.size);
                for (i, run) in f.fragments.iter().enumerate() {
                    assert!(
                        run.offset
                            .abs_diff(f.offset)
                            .is_multiple_of(opts.fragment_block_size)
                    );
                    if i + 1 < f.fragments.len() {
                        assert!(run.size.is_multiple_of(opts.fragment_block_size));
                        let next = f.fragments[i + 1].offset;
                        let jump = (run.offset + run.size).abs_diff(next);
                        assert!((1..=64 * opts.fragment_block_size).contains(&jump));
                    }
                    for prev in &f.fragments[..i] {
                        assert!(
                            prev.offset + prev.size <= run.offset
                                || run.offset + run.size <= prev.offset
                        );
                    }
                    assert!(run.size > 0 && run.offset.checked_add(run.size).unwrap() <= size);
                }
            }
            last = Some(f.offset);
            count += 1;
            bytes += f.size;
        }
    });
    match result {
        Ok(s) => {
            assert_eq!((s.scanned, s.files, s.bytes), (size, count, bytes));
            assert_eq!(s.candidates, s.files + s.rejected);
        }
        Err(e) => assert!(e.to_string().contains("probe read budget exceeded"), "{e}"),
    }

    // Exercise the direct file and metadata readers on a deterministic
    // subset without rebuilding the identification rules for every input.
    if size % 32 == 0 {
        if let Ok(Some(m)) = rescue::identify(image.path(), &opts, &cancel) {
            assert_eq!(m.file_size, size);
            assert!(m.size > 0 && m.size <= size);
        }
        if let Ok(info) = rescue::metadata::read(image.path(), &cancel) {
            if let Some(name) = info.suggested_name {
                assert!((1..=80).contains(&name.len()));
                assert!(name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
            }
        }
    }
    if size >= 512 {
        let layout = disk::inspect(image.path(), 512, true, &cancel).unwrap();
        for part in layout.partitions {
            assert!(part.size > 0 && part.offset.checked_add(part.size).unwrap() <= size);
        }
        let _ = filesystem::list(image.path(), 0, &cancel, |e| {
            assert!(!e.directory || !e.recoverable);
        });
        let mut end = 0;
        let _ = filesystem::free_ranges(image.path(), 0, &cancel, |at, len| {
            assert!(at >= end && len > 0);
            end = at.checked_add(len).unwrap();
            assert!(end <= size);
            Ok(())
        });
        let deleted = fat::deleted(image.path(), 0, &cancel, |f| {
            assert!(f.entry.checked_add(32).unwrap() <= size);
            assert!(f.size > 0 && f.offset.checked_add(f.size).unwrap() <= size);
        });
        if let Err(e) = deleted {
            assert!(matches!(
                e.kind(),
                io::ErrorKind::InvalidInput | io::ErrorKind::UnexpectedEof
            ));
        }
    }
    assert_eq!(std::fs::read(image.path()).unwrap(), data);
});
