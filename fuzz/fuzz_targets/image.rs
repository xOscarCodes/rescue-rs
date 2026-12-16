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
    let opts = Options {
        threads: 1,
        chunk_size: 1024,
        partial: true,
        extended: true,
        fragments: true,
        embedded: true,
        ..Options::default()
    };
    let (mut count, mut bytes, mut last) = (0, 0, None);
    let result = run(image.path(), None, &opts, &cancel, |event| {
        if let Event::Found(f) = event {
            assert!(last.is_none_or(|prev| prev < f.offset));
            assert!(f.size > 0 && f.offset.checked_add(f.size).unwrap() <= size);
            if !f.fragments.is_empty() {
                assert_eq!(f.fragments.len(), 2);
                assert_eq!(f.fragments[0].offset, f.offset);
                assert_eq!(f.fragments.iter().map(|r| r.size).sum::<u64>(), f.size);
                for run in &f.fragments {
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

    if size >= 512 {
        let layout = disk::inspect(image.path(), 512, false, &cancel).unwrap();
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
