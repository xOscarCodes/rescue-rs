//! Strict recovery, PhotoRec compatibility and identification remain separate.
use rescue::{Cancel, Event, Finding, Integrity, Options, run, verify};
use std::{fs, io};

const AU: &[u8] = b".snd\0\0\0\x18\0\0\0\x04\0\0\0\x02\0\0\x1f\x40\0\0\0\x01abcd";

fn recover(image: &[u8], keys: &[&str], compat: bool, embedded: bool) -> io::Result<Vec<Finding>> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk");
    let dst = dir.path().join("results");
    fs::write(&src, image)?;
    let mut hits = Vec::new();
    let opts = Options {
        formats: keys.iter().map(|s| s.to_string()).collect(),
        threads: 3,
        chunk_size: 107,
        extended: !compat,
        photorec_compat: compat,
        embedded,
        ..Options::default()
    };
    run(&src, Some(&dst), &opts, &Cancel::default(), |e| {
        if let Event::Found(f) = e {
            hits.push(f);
        }
    })?;
    assert!(verify(&dst)?.ok());
    for f in &hits {
        let name = f.filename.as_ref().unwrap();
        assert_eq!(
            fs::read(dst.join(name))?,
            image[f.offset as usize..(f.offset + f.size) as usize]
        );
        if f.integrity == Integrity::Estimated {
            assert!(name.contains(".estimated."));
        }
    }
    Ok(hits)
}

#[test]
fn fallback_is_opt_in_and_rechecked_at_the_next_accepted_start() -> io::Result<()> {
    let mut data = vec![0; 3072];
    data[512..520].copy_from_slice(b"bplist00");
    data[1024..1028].copy_from_slice(b"FDS\x1a");
    data[2048..2048 + AU.len()].copy_from_slice(AU);
    let keys = ["plist", "fds", "au"];
    for compat in [false, true, false] {
        let hits = recover(&data, &keys, compat, false)?;
        assert_eq!(hits.len(), if compat { 3 } else { 1 });
        let last = hits.last().unwrap();
        assert_eq!((last.offset, last.size), (2048, AU.len() as u64));
        assert_eq!(last.integrity, Integrity::Structural);
        if compat {
            assert_eq!((hits[0].offset, hits[0].size), (512, 512));
            assert_eq!((hits[1].offset, hits[1].size), (1024, 16));
            assert!(
                hits[..2]
                    .iter()
                    .all(|f| f.integrity == Integrity::Estimated)
            );
        }
    }
    // A zero-sided disk still needs all 16 header bytes. The competing
    // header cuts this one short after the first eight bytes.
    data[1032..1032 + AU.len()].copy_from_slice(AU);
    let hits = recover(&data, &keys, true, false)?;
    assert_eq!(
        hits.iter().map(|f| f.offset).collect::<Vec<_>>(),
        [512, 1032, 2048]
    );
    Ok(())
}

#[test]
fn upstream_suffixes_round_trip_in_manifests() -> io::Result<()> {
    let keys = ["db", "cp", "dsstore", "myi"];
    let mut image = vec![0; 4 * 65536];
    for (i, magic) in [
        b"\x19\x01\x00\x08\x02 ".as_slice(),
        b"SZDD\x88\xf0\x27\x33A",
        b"\0\0\0\x01Bud1",
        b"\xfe\xfe\x07\x01",
    ]
    .iter()
    .enumerate()
    {
        image[i * 65536..i * 65536 + magic.len()].copy_from_slice(magic);
    }
    for compat in [true, false] {
        let hits = recover(&image, &keys, compat, false)?;
        assert_eq!(
            hits.iter()
                .map(|f| f.extension.as_str())
                .collect::<Vec<_>>(),
            if compat {
                ["DB", "cp_", "DS_Store", "MYI"]
            } else {
                keys
            }
        );
    }
    Ok(())
}

#[test]
fn tar_member_and_ogg_continuation_are_not_new_files() -> io::Result<()> {
    let mut tar = vec![0; 2560];
    for i in [0, 1024] {
        tar[i + 257..i + 263].copy_from_slice(b"ustar\0");
        tar[i + 512..i + 512 + AU.len()].copy_from_slice(AU);
    }
    tar[2048..2048 + AU.len()].copy_from_slice(AU);
    let hits = recover(&tar, &["tar", "au"], true, false)?;
    assert_eq!(hits.len(), 2);
    assert_eq!(
        (hits[0].size, hits[0].integrity),
        (2048, Integrity::Estimated)
    );
    assert_eq!(hits[1].offset, 2048);
    let embedded = recover(&tar, &["tar", "au"], true, true)?;
    assert_eq!(embedded.iter().filter(|f| f.extension == "au").count(), 3);

    let mut ogg = vec![0; 1024];
    ogg[..5].copy_from_slice(b"OggS\0");
    ogg[26..29].copy_from_slice(&[2, 255, 228]);
    ogg[512..517].copy_from_slice(b"OggS\0");
    let hits = recover(&ogg, &["ogg"], true, false)?;
    assert_eq!(hits.len(), 1);
    assert_eq!(
        (hits[0].size, hits[0].integrity),
        (539, Integrity::Estimated)
    );
    ogg[517] = 2;
    assert_eq!(recover(&ogg, &["ogg"], true, false)?.len(), 2);
    Ok(())
}

#[test]
fn tar_record_padding_uses_only_complete_verified_zero_bytes() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk");
    let start = 31;
    let mut image = vec![0; start + 20 * 512 + 10];
    let h = &mut image[start..];
    h[0] = b'a';
    h[124..136].copy_from_slice(b"00000000001\0");
    h[148..156].fill(32);
    h[257..263].copy_from_slice(b"ustar\0");
    let sum = h[..512].iter().map(|&x| u32::from(x)).sum::<u32>();
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    h[512] = 42;
    h[20 * 512] = 1;
    let size = |data: &[u8], factor, limit| -> io::Result<u64> {
        fs::write(&src, data)?;
        let opts = Options {
            formats: vec!["tar".into()],
            tar_blocking_factor: factor,
            max_file_size: limit,
            ..Default::default()
        };
        let mut size = 0;
        run(&src, None, &opts, &Cancel::default(), |e| {
            if let Event::Found(f) = e {
                assert_eq!(f.offset, start as u64);
                assert_eq!(f.integrity, Integrity::Structural);
                size = f.size;
            }
        })?;
        Ok(size)
    };
    assert_eq!(size(&image, None, 32768)?, 2048);
    assert_eq!(size(&image, Some(20), 32768)?, 10240);
    assert_eq!(size(&image, Some(8), 32768)?, 4096);
    assert_eq!(size(&image, Some(20), 10239)?, 2048);
    assert_eq!(size(&image[..start + 10239], Some(20), 32768)?, 2048);
    assert!(size(&image, Some(0), 32768).is_err());
    assert!(size(&image, Some(65537), 32768).is_err());
    image[start + 10239] = 1;
    assert_eq!(size(&image, Some(20), 32768)?, 2048);
    Ok(())
}
