use ewf_image::{EwfWriter, WriteCompression, WriteFormat, WriteOptions};
use rescue::{Cancel, Event, Options, disk, run, verify};
use std::{fs, io};
#[test]
fn stream_compressed_media_and_numbered_sets() -> io::Result<()> {
    for (kind, ext) in [
        (WriteFormat::Ewf1Physical, "E01"),
        (WriteFormat::Ewf2Physical, "Ex01"),
        (WriteFormat::Ewf1Smart, "S01"),
    ] {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join(format!("drive.{ext}"));
        let mut content = vec![0u8; 1024 * 1024];
        let mut x = 9375u32;
        for b in &mut content[256 * 1024..] {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            *b = x as u8;
        }
        let file = b"qoif\0\0\0\x01\0\0\0\x01\x03\0\xfe\x11\x22\x33\0\0\0\0\0\0\0\x01";
        for at in [32766, 700000] {
            content[at..][..file.len()].copy_from_slice(file);
        }
        let options = WriteOptions {
            format: kind,
            compression: WriteCompression::Zlib,
            maximum_segment_size: if kind == WriteFormat::Ewf1Physical {
                Some(256 * 1024)
            } else {
                None
            },
            ..WriteOptions::default()
        };
        let mut writer = EwfWriter::create(&path, options).map_err(io::Error::other)?;
        writer.write_all(&content).map_err(io::Error::other)?;
        let output = writer.finish().map_err(io::Error::other)?;
        let segments = output.segment_paths;
        if kind == WriteFormat::Ewf1Physical {
            assert!(segments.len() > 1);
        }
        let initial: Vec<_> = segments.iter().map(fs::read).collect::<io::Result<_>>()?;
        let cancel = Cancel::default();
        let out = tmp.path().join("recovered");
        let mut offsets = vec![];
        let stats = run(
            &path,
            Some(&out),
            &Options {
                threads: 4,
                chunk_size: 32768,
                formats: vec!["qoi".into()],
                ..Options::default()
            },
            &cancel,
            |e| {
                if let Event::Found(f) = e {
                    offsets.push(f.offset);
                    assert_eq!(fs::read(out.join(f.filename.unwrap())).unwrap(), file);
                }
            },
        )?;
        assert_eq!(stats.total, content.len() as u64);
        assert_eq!(offsets, [32766, 700000]);
        assert!(verify(&out)?.ok());
        let raw = tmp.path().join("copy.dd");
        disk::export(&path, &raw, 0, stats.total, &cancel)?;
        assert_eq!(fs::read(raw)?, content);
        for (part, bytes) in segments.iter().zip(initial) {
            assert_eq!(fs::read(part)?, bytes);
        }
        if segments.len() > 1 {
            fs::rename(&segments[1], tmp.path().join("missing"))?;
            assert!(
                disk::export(
                    &path,
                    &tmp.path().join("incomplete"),
                    0,
                    stats.total,
                    &cancel
                )
                .is_err()
            );
            assert!(!tmp.path().join("incomplete").exists());
        }
    }
    Ok(())
}
