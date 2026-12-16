//! Portable fixtures with known original bytes, including real compressed
//! streams and a baseline JPEG with restart intervals.
use flate2::{
    Compression,
    write::{DeflateEncoder, GzEncoder, ZlibEncoder},
};
use rescue::{Cancel, Event, Finding, Fragment, Integrity, Options, Stats, run, verify};
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

fn noise(n: usize) -> Vec<u8> {
    let mut x = 42u32;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

fn chunk(buf: &mut Vec<u8>, kind: &[u8; 4], payload: &[u8]) {
    buf.extend((payload.len() as u32).to_be_bytes());
    let i = buf.len();
    buf.extend(kind);
    buf.extend(payload);
    buf.extend(crc32fast::hash(&buf[i..]).to_be_bytes());
}

fn png(extra: &[u8], width: u32) -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = width.to_be_bytes().to_vec();
    header.extend([0, 0, 0, 1, 8, 0, 0, 0, 0]);
    chunk(&mut b, b"IHDR", &header);
    if !extra.is_empty() {
        chunk(&mut b, b"ruSt", extra);
    }
    let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
    z.write_all(&[0]).unwrap();
    z.write_all(&noise(width as usize)).unwrap();
    let data = z.finish().unwrap();
    for record in data.chunks(5000) {
        chunk(&mut b, b"IDAT", record);
    }
    chunk(&mut b, b"IEND", &[]);
    b
}

fn jpeg() -> Vec<u8> {
    gray_jpeg(512)
}

fn gray_jpeg(height: u16) -> Vec<u8> {
    // A 512-pixel wide uniform gray image. Each block encodes zero DC
    // difference and immediate EOB. Every 32 blocks restart the predictor.
    let mut b = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0];
    b.extend([1; 64]);
    b.extend([0xff, 0xc0, 0, 11, 8]);
    b.extend(height.to_be_bytes());
    b.extend([2, 0, 1, 1, 0x11, 0]);
    b.extend([0xff, 0xc4, 0, 38]);
    for id in [0, 16] {
        b.extend([id, 1]);
        b.extend([0; 16]);
    }
    b.extend([0xff, 0xdd, 0, 4, 0, 32, 0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0]);
    let intervals = height / 4;
    for i in 0..intervals {
        b.extend([0; 8]);
        if i + 1 < intervals {
            b.extend([0xff, 0xd0 + (i % 8) as u8]);
        }
    }
    b.extend([0xff, 0xd9]);
    b
}

fn ogg() -> Vec<u8> {
    ogg_pages(&[3072, 32])
}

fn ogg_pages(lengths: &[usize]) -> Vec<u8> {
    let mut file = Vec::new();
    for (seq, &n) in lengths.iter().enumerate() {
        let flags = if seq == 0 {
            2
        } else if seq + 1 == lengths.len() {
            4
        } else {
            0
        };
        let mut b = vec![0; 27];
        b[..5].copy_from_slice(b"OggS\x00");
        b[5] = flags;
        b[14] = 9;
        b[18..22].copy_from_slice(&(seq as u32).to_le_bytes());
        b[26] = (n / 255 + 1) as u8;
        b.extend(vec![255; n / 255]);
        b.push((n % 255) as u8);
        b.extend(noise(n));
        let mut crc = 0u32;
        for &x in &b {
            crc ^= u32::from(x) << 24;
            for _ in 0..8 {
                crc = (crc << 1) ^ if crc >> 31 == 1 { 0x04c11db7 } else { 0 };
            }
        }
        b[22..26].copy_from_slice(&crc.to_le_bytes());
        file.extend(b);
    }
    file
}

fn zip(raw: &[u8], deflate: bool) -> Vec<u8> {
    let data = if deflate {
        let mut z = DeflateEncoder::new(Vec::new(), Compression::default());
        z.write_all(raw).unwrap();
        z.finish().unwrap()
    } else {
        raw.to_vec()
    };
    let mut b = vec![0; 30];
    b[..4].copy_from_slice(b"PK\x03\x04");
    b[4] = 20;
    b[8] = if deflate { 8 } else { 0 };
    b[14..18].copy_from_slice(&crc32fast::hash(raw).to_le_bytes());
    b[18..22].copy_from_slice(&(data.len() as u32).to_le_bytes());
    b[22..26].copy_from_slice(&(raw.len() as u32).to_le_bytes());
    b[26] = 1;
    b.push(b'a');
    b.extend(data);
    let start = b.len() as u32;
    let mut cd = vec![0; 46];
    cd[..4].copy_from_slice(b"PK\x01\x02");
    cd[6..32].copy_from_slice(&b[4..30]);
    b.extend(cd);
    b.push(b'a');
    b.extend(b"PK\x05\x06\0\0\0\0\x01\0\x01\0");
    b.extend(47u32.to_le_bytes());
    b.extend(start.to_le_bytes());
    b.extend([0, 0]);
    b
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut z = GzEncoder::new(Vec::new(), Compression::default());
    z.write_all(data).unwrap();
    z.finish().unwrap()
}
fn gap(raw: &[u8], split: usize, foreign: &[u8]) -> Vec<u8> {
    [&raw[..split], foreign, &raw[split..]].concat()
}

fn options(key: &str) -> Options {
    Options {
        fragments: true,
        formats: vec![key.into()],
        threads: 3,
        chunk_size: 317,
        ..Options::default()
    }
}

fn scan(path: &Path, dst: Option<&Path>, opts: &Options) -> io::Result<(Stats, Vec<Finding>)> {
    let mut hits = Vec::new();
    let stats = run(path, dst, opts, &Cancel::default(), |e| {
        if let Event::Found(f) = e {
            hits.push(f);
        }
    })?;
    Ok((stats, hits))
}

#[test]
fn recover_two_runs_with_exact_logical_limit_and_real_checksums() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let random = noise(9000);
    let redundant = noise(2000).repeat(6);
    for (i, (key, raw, split, blocks)) in [
        ("png", png(&[], 21_000), 8192, 3),
        ("png", png(&noise(140_000), 8), 131_072, 2),
        ("ogg", ogg(), 1024, 3),
        ("gz", gzip(&random), 512, 2),
        ("gz", gzip(&redundant), 1024, 1),
        ("zip", zip(&random, false), 512, 2),
        ("zip", zip(&random, true), 2048, 1),
        ("zip", zip(&redundant, true), 1024, 2),
        ("jpg", jpeg(), 512, 2),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = tmp.path().join(format!("case_{i}"));
        let mut image = vec![0x55; 201];
        image.extend(gap(&raw, split, &vec![0; blocks * 512]));
        fs::write(&path, &image)?;
        let opts = Options {
            offset: 201,
            max_file_size: raw.len() as u64,
            ..options(key)
        };
        let (stats, hits) = scan(&path, Some(&dir), &opts)?;
        assert_eq!(
            (stats.files, stats.fragmented),
            (1, 1),
            "case {i} {key}: {stats:?} {hits:?}"
        );
        assert_eq!(stats.bytes, raw.len() as u64);
        let f = &hits[0];
        assert_eq!(
            f.fragments,
            [
                Fragment {
                    offset: 201,
                    size: split as u64
                },
                Fragment {
                    offset: (201 + split + blocks * 512) as u64,
                    size: (raw.len() - split) as u64
                }
            ]
        );
        assert_eq!(
            f.integrity,
            if matches!(key, "jpg" | "zip") {
                Integrity::Structural
            } else {
                Integrity::Checksum
            }
        );
        let name = f.filename.as_ref().unwrap();
        assert!(name.contains(".fragmented."));
        assert_eq!(fs::read(dir.join(name))?, raw);
        assert_eq!(fs::read(&path)?, image);
        assert!(verify(&dir)?.ok());
        let (_, dry) = scan(
            &path,
            None,
            &Options {
                threads: 1,
                ..opts.clone()
            },
        )?;
        assert_eq!(dry[0].fragments, f.fragments);
        assert!(dry[0].sha256.is_none() && dry[0].filename.is_none());
        let short = Options {
            length: Some((image.len() - 202) as u64),
            ..opts.clone()
        };
        assert_eq!(scan(&path, None, &short)?.0.fragmented, 0);
        assert_eq!(
            scan(
                &path,
                None,
                &Options {
                    max_file_size: raw.len() as u64 - 1,
                    ..opts
                }
            )?
            .0
            .fragmented,
            0
        );
    }
    Ok(())
}

#[test]
fn jpeg_resolves_nearby_gaps_before_searching_longer_chains() -> io::Result<()> {
    use std::io::Read;
    let mut demo = Vec::new();
    flate2::read::GzDecoder::new(&include_bytes!("../examples/sample/image.dd.gz")[..])
        .read_to_end(&mut demo)?;
    let original = &demo[4 << 20..(4 << 20) + 1911];
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("disk.dd");
    for (i, last) in [13usize, 10, 13].into_iter().enumerate() {
        let mut image = vec![0; 64 * 512];
        image[10 * 512..11 * 512].fill(0xa5);
        if last == 13 {
            image[12 * 512..13 * 512].fill(0xa5);
        }
        for (block, data) in [8, 9, 11, last].into_iter().zip(original.chunks(512)) {
            image[block * 512..block * 512 + data.len()].copy_from_slice(data);
        }
        if i == 2 {
            // Two equally short solutions. An exhaustive check at the
            // winning depth must decline both, regardless of visit order.
            image.copy_within(13 * 512..14 * 512, 15 * 512);
        }
        fs::write(&path, &image)?;
        let out = tmp.path().join(i.to_string());
        let (stats, hits) = scan(&path, Some(&out), &options("jpg"))?;
        assert_eq!(stats.fragment_limited, 0, "case {i} {stats:?}");
        if i == 2 {
            assert_eq!(stats.fragment_ambiguous, 1);
            assert!(hits.is_empty());
        } else {
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].fragments.len(), 3);
            assert_eq!(
                fs::read(out.join(hits[0].filename.as_ref().unwrap()))?,
                original
            );
        }
    }
    Ok(())
}

#[test]
fn jpeg_marker_walk_can_absorb_foreign_sectors_but_entropy_cannot() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let raw = jpeg();
    let mut image = gap(&raw, 1024, &[0; 512]);
    fs::write(&path, &image)?;
    let (_, old) = scan(
        &path,
        None,
        &Options {
            fragments: false,
            ..options("jpg")
        },
    )?;
    assert_eq!(old[0].size, image.len() as u64);
    let (_, new) = scan(&path, None, &options("jpg"))?;
    assert_eq!(new[0].size, raw.len() as u64);
    assert_eq!(new[0].fragments[0].size, 1024);
    // Damage the very first restart sequence, before any legal split.
    let rst = image.windows(2).position(|p| p == [0xff, 0xd0]).unwrap();
    image[rst + 1] = 0xd4;
    fs::write(&path, &image)?;
    assert!(scan(&path, None, &options("jpg"))?.1.is_empty());
    Ok(())
}

#[test]
fn all_physical_runs_suppress_embedded_hits_but_the_gap_is_scanned() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let inner = png(&[], 8);
    let mut extra = noise(2300);
    extra[10..10 + inner.len()].copy_from_slice(&inner);
    extra[1600..1600 + inner.len()].copy_from_slice(&inner);
    let outer = png(&extra, 12);
    let mut other = vec![0; 512];
    other[16..16 + inner.len()].copy_from_slice(&inner);
    fs::write(&path, gap(&outer, 1024, &other))?;
    let (stats, hits) = scan(&path, None, &options("png"))?;
    assert_eq!(stats.files, 2);
    assert_eq!(hits[0].size, outer.len() as u64);
    assert_eq!(hits[1].offset, 1040);
    assert!(hits[1].fragments.is_empty());
    let (all, _) = scan(
        &path,
        None,
        &Options {
            embedded: true,
            ..options("png")
        },
    )?;
    assert_eq!((all.files, all.fragmented), (4, 1));
    Ok(())
}

#[test]
fn ambiguity_and_unchecked_pixel_streams_are_refused() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let raw = png(&noise(640), 8);
    let mut image = gap(&raw, 512, &[0; 512]);
    image.resize(1536, 0);
    image.extend(&raw[512..]);
    fs::write(&path, &image)?;
    let (stats, hits) = scan(&path, None, &options("png"))?;
    assert!(hits.is_empty());
    assert_eq!(stats.fragment_ambiguous, 1);
    let mut bad = raw;
    let at = bad.windows(4).position(|p| p == b"IDAT").unwrap();
    bad[at + 4] ^= 1;
    let end = bad.len() - 16;
    let crc = crc32fast::hash(&bad[at..end]);
    bad[end..end + 4].copy_from_slice(&crc.to_be_bytes());
    fs::write(&path, gap(&bad, 512, &[0; 512]))?;
    assert!(scan(&path, None, &options("png"))?.1.is_empty());
    Ok(())
}

#[test]
fn png_chunk_fields_and_search_boundaries() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    // Split in a chunk CRC, directly before a new header, or inside its length/type.
    for n in [469, 467, 465, 461] {
        let raw = png(&noise(n), 32);
        fs::write(&path, gap(&raw, 512, &vec![0; 512 * 64]))?;
        assert_eq!(
            scan(&path, None, &options("png"))?.0.fragmented,
            1,
            "payload {n}"
        );
        fs::write(&path, gap(&raw, 512, &vec![0; 512 * 65]))?;
        assert_eq!(scan(&path, None, &options("png"))?.0.fragmented, 0);
    }
    let raw = png(&noise(7000), 16);
    fs::write(&path, gap(&raw, 4096, &[0; 4096]))?;
    assert_eq!(
        scan(
            &path,
            None,
            &Options {
                fragment_block_size: 4096,
                ..options("png")
            }
        )?
        .0
        .fragmented,
        1
    );
    for n in [0, 1, 512 + 1, u64::MAX] {
        let out = tmp.path().join(n.to_string());
        let opts = Options {
            fragment_block_size: n,
            ..options("png")
        };
        assert!(scan(&path, Some(&out), &opts).is_err());
        assert!(!out.exists());
    }
    Ok(())
}

#[test]
fn manifest_checks_order_alignment_bounds_and_hash() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let out = tmp.path().join("folder");
    fs::write(&path, gap(&png(&[], 2048), 512, &[0; 512]))?;
    let (_, hits) = scan(&path, Some(&out), &options("png"))?;
    let original = &hits[0];
    let manifest = out.join("manifest.jsonl");
    for field in 0..7 {
        let mut bad = original.clone();
        match field {
            0 => bad.fragments[0].offset += 1,
            1 => bad.fragments[1].offset = 512,
            2 => bad.fragments[1].offset = u64::MAX,
            3 => bad.fragments[1].size += 1,
            4 => bad.fragments[1].offset += 512,
            5 => bad.fragments[1].offset -= 1,
            _ => bad.fragments.clear(),
        }
        fs::write(&manifest, format!("{}\n", serde_json::to_string(&bad)?))?;
        assert!(!verify(&out).is_ok_and(|v| v.ok()));
    }
    fs::write(&manifest, format!("{}\n", serde_json::to_string(original)?))?;
    assert!(verify(&out)?.ok());
    let file = out.join(original.filename.as_ref().unwrap());
    let mut data = fs::read(&file)?;
    data[1024] ^= 1;
    fs::write(&file, data)?;
    assert_eq!(verify(&out)?.failed, 1);
    Ok(())
}

#[test]
fn output_limits_and_orderly_cancellation_apply_to_logical_files() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let raw = png(&[], 1547);
    let image = gap(&raw, 512, &[0; 512]);
    fs::write(&path, image.repeat(2))?;
    let opts = Options {
        max_output_bytes: raw.len() as u64,
        ..options("png")
    };
    let fail = tmp.path().join("limited");
    assert!(scan(&path, Some(&fail), &opts).is_err());
    let report = verify(&fail)?;
    assert_eq!(
        (report.checked, report.failed, report.completed),
        (1, 0, false)
    );
    let out = tmp.path().join("cancelled");
    let cancel = Cancel::default();
    let stats = run(&path, Some(&out), &opts, &cancel, |e| {
        if matches!(e, Event::Found(_)) {
            cancel.cancel()
        }
    })?;
    assert!(stats.cancelled);
    assert_eq!(
        (stats.files, stats.fragmented, stats.bytes),
        (1, 1, raw.len() as u64)
    );
    assert!(!verify(&out)?.completed);
    Ok(())
}

#[test]
fn an_estimate_in_the_gap_stops_at_the_second_run() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let mut foreign = [0u8; 512];
    foreign[7..14].copy_from_slice(b"8BCB\x00\x01\x0b");
    let raw = png(&[], 2048);
    fs::write(&path, gap(&raw, 512, &foreign))?;
    let opts = Options {
        formats: vec!["png".into(), "acb".into()],
        extended: true,
        ..options("png")
    };
    let (stats, hits) = scan(&path, None, &opts)?;
    assert_eq!((stats.files, stats.bytes), (2, raw.len() as u64 + 505));
    assert_eq!(hits[1].integrity, Integrity::Estimated);
    assert_eq!((hits[1].offset, hits[1].size), (519, 505));
    assert!(hits[1].fragments.is_empty());
    Ok(())
}

#[test]
fn an_oversize_crc_search_does_not_hide_later_files() -> io::Result<()> {
    use std::io::{Seek, SeekFrom};
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let raw = png(&[], 4);
    let mut image = fs::File::create(&path)?;
    image.write_all(&raw[..33])?;
    image.write_all(&9_000_000u32.to_be_bytes())?;
    image.write_all(b"ruSt")?;
    image.seek(SeekFrom::Start(9_001_024))?;
    image.write_all(&raw)?;
    drop(image);
    let opts = Options {
        chunk_size: 64 << 10,
        ..options("png")
    };
    let (stats, hits) = scan(&path, None, &opts)?;
    assert_eq!(
        (stats.fragment_limited, stats.files, stats.fragmented),
        (1, 1, 0)
    );
    assert_eq!(hits[0].offset, 9_001_024);
    Ok(())
}

/// Place logical runs by their first block. Keep physical slack to
/// distinguish end-of-image effects from genuine checksum evidence.
fn scatter(raw: &[u8], starts: &[(usize, usize)], unit: usize) -> (Vec<u8>, Vec<Fragment>) {
    let mut image = Vec::new();
    let mut runs = Vec::new();
    for (i, &(logical, physical)) in starts.iter().enumerate() {
        let next = starts.get(i + 1).map_or(raw.len(), |p| p.0 * unit);
        let data = &raw[logical * unit..next];
        let start = physical * unit;
        let end = start + data.len();
        image.resize(image.len().max(end), 0x55);
        assert!(image[start..end].iter().all(|b| *b == 0x55));
        image[start..end].copy_from_slice(data);
        runs.push(Fragment {
            offset: start as u64,
            size: data.len() as u64,
        });
    }
    (image, runs)
}

#[test]
fn multiple_jumps_within_one_record_recover_exact_bytes() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let random = noise(2917);
    let redundant = noise(1800).repeat(4);
    for (i, (key, raw)) in [
        ("png", png(&[], 3255)),
        ("ogg", ogg()),
        ("gz", gzip(&random)),
        ("zip", zip(&random, false)),
        ("zip", zip(&random, true)),
        ("gz", gzip(&redundant)),
        ("zip", zip(&redundant, true)),
        ("jpg", jpeg()),
    ]
    .into_iter()
    .enumerate()
    {
        let dst = tmp.path().join(i.to_string());
        let starts: &[(usize, usize)] = if raw.len() > 2500 {
            &[(0, 0), (1, 4), (2, 1), (4, 6)]
        } else {
            &[(0, 0), (1, 4), (2, 1)]
        };
        let (image, mut expected) = scatter(&raw, starts, 512);
        fs::write(&path, [&[7; 131][..], &image].concat())?;
        for r in &mut expected {
            r.offset += 131;
        }
        let opts = Options {
            offset: 131,
            max_file_size: raw.len() as u64,
            ..options(key)
        };
        let (stats, files) = scan(&path, Some(&dst), &opts)?;
        assert_eq!(stats.fragmented, 1, "case {i} {key} {stats:?} {files:?}");
        assert_eq!(files[0].fragments, expected, "case {i} {key}");
        assert_eq!(
            fs::read(dst.join(files[0].filename.as_ref().unwrap()))?,
            raw
        );
        assert!(verify(&dst)?.ok());
        let (_, dry) = scan(
            &path,
            None,
            &Options {
                threads: 1,
                chunk_size: 8192,
                ..opts.clone()
            },
        )?;
        assert_eq!(dry[0].fragments, expected);
        assert_eq!(
            scan(
                &path,
                None,
                &Options {
                    max_file_size: raw.len() as u64 - 1,
                    ..opts
                }
            )?
            .0
            .fragmented,
            0
        );
    }
    Ok(())
}

#[test]
fn crc_chain_follows_multiple_records_without_a_fixed_file_depth() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let raw = png(&[], 53_100);
    let mut starts = vec![(0, 0)];
    for (index, byte) in (2048..52_000).step_by(5000).enumerate() {
        starts.push((byte / 512, byte / 512 + index + 1));
    }
    let (mut image, expected) = scatter(&raw, &starts, 512);
    fs::write(&path, &image)?;
    let (stats, files) = scan(&path, None, &options("png"))?;
    assert_eq!(stats.fragmented, 1, "{stats:?}");
    assert_eq!(files[0].fragments, expected);
    let end = image.len();
    image[end - 18] ^= 0x40;
    fs::write(&path, image)?;
    assert_eq!(scan(&path, None, &options("png"))?.0.fragmented, 0);
    Ok(())
}

#[test]
fn ambiguous_multi_gap_paths_and_reused_sectors_are_rejected() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let raw = png(&[], 1380);
    let (mut image, _) = scatter(&raw, &[(0, 0), (1, 3), (2, 5)], 512);
    // Both paths require two jumps. The middle block appears twice.
    image[1024..1536].copy_from_slice(&raw[512..1024]);
    fs::write(&path, &image)?;
    let (stats, files) = scan(&path, None, &options("png"))?;
    assert!(files.is_empty(), "{files:?}");
    assert_eq!(stats.fragment_ambiguous, 1);
    let mut repeated = noise(2100);
    repeated.copy_within(512 - 41..1024 - 41, 1024 - 41);
    let raw = png(&repeated, 8);
    let mut image = raw.clone();
    image[1024..1536].fill(0);
    fs::write(&path, image)?;
    assert_eq!(scan(&path, None, &options("png"))?.0.files, 0);
    Ok(())
}

#[test]
fn verify_reordered_manifest_checks_every_run_and_span() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let dst = tmp.path().join("out");
    let raw = png(&[], 2140);
    let (image, _) = scatter(&raw, &[(0, 0), (1, 6), (2, 1)], 512);
    fs::write(&path, &image)?;
    let (stats, files) = scan(&path, Some(&dst), &options("png"))?;
    assert_eq!(stats.fragmented, 1);
    let manifest = dst.join("manifest.jsonl");
    for field in 0..6 {
        let mut bad = files[0].clone();
        match field {
            0 => bad.fragments[1].offset += 512, // outside range, despite a valid last run
            1 => bad.fragments[1].offset = 3 * 512, // overlaps final run
            2 => bad.fragments[2].offset = 0,    // overlaps first run
            3 => bad.fragments[1].offset -= 1,
            4 => bad.fragments[2].size += 1,
            _ => bad.fragments[2].offset = u64::MAX,
        }
        fs::write(&manifest, format!("{}\n", serde_json::to_string(&bad)?))?;
        assert!(
            !verify(&dst).is_ok_and(|report| report.ok()),
            "case {field}"
        );
    }
    fs::write(
        &manifest,
        format!("{}\n", serde_json::to_string(&files[0])?),
    )?;
    assert!(verify(&dst)?.ok());
    let opts = Options {
        length: Some(image.len() as u64 - 1),
        ..options("png")
    };
    assert_eq!(scan(&path, None, &opts)?.0.fragmented, 0);
    Ok(())
}

#[test]
fn six_jumps_in_one_png_chunk_and_larger_allocation_units() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    for b in [512, 4096] {
        let raw = png(&noise(6 * b + 50), 16);
        let starts = [(0, 0), (1, 4), (2, 2), (3, 6), (4, 1), (5, 5), (6, 3)];
        let (image, expected) = scatter(&raw, &starts, b);
        fs::write(&path, &image)?;
        let opts = Options {
            fragment_block_size: b as u64,
            max_file_size: raw.len() as u64,
            ..options("png")
        };
        let (stats, hits) = scan(&path, None, &opts)?;
        assert_eq!(stats.fragmented, 1, "{stats:?}");
        assert_eq!(hits[0].fragments, expected);
    }
    Ok(())
}

#[test]
fn every_reordered_run_suppresses_embedded_headers_only_within_its_bytes() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let inner = png(&[], 8);
    let mut extra = noise(2700);
    for i in [80, 600, 1150, 2200] {
        extra[i..i + inner.len()].copy_from_slice(&inner);
    }
    let raw = png(&extra, 8);
    let (mut image, _) = scatter(&raw, &[(0, 0), (1, 4), (2, 1), (4, 6)], 512);
    image[1600..1600 + inner.len()].copy_from_slice(&inner);
    fs::write(&path, &image)?;
    let (stats, hits) = scan(&path, None, &options("png"))?;
    assert_eq!(stats.files, 2, "{hits:?}");
    assert_eq!(hits[1].offset, 1600);
    let (all, _) = scan(
        &path,
        None,
        &Options {
            embedded: true,
            ..options("png")
        },
    )?;
    assert_eq!((all.files, all.fragmented), (6, 1));
    Ok(())
}

#[test]
fn search_stops_at_automatic_run_limit_without_publishing_a_prefix() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    for jumps in [127usize, 128] {
        let raw = png(&[], (jumps * 5000) as u32);
        let mut starts = vec![(0, 0)];
        for i in 0..jumps {
            let idx = (2048 + i * 5000) / 512;
            starts.push((idx, idx + i + 1));
        }
        let (image, expected) = scatter(&raw, &starts, 512);
        fs::write(&path, image)?;
        let opts = Options {
            chunk_size: 1 << 20,
            ..options("png")
        };
        let (stats, files) = scan(&path, None, &opts)?;
        if jumps == 127 {
            assert_eq!(stats.fragmented, 1, "{stats:?}");
            assert_eq!(files[0].fragments, expected);
        } else {
            assert!(files.is_empty(), "{stats:?}");
            assert_eq!(stats.fragment_limited, 1);
        }
    }
    Ok(())
}

#[test]
fn compressed_member_with_trailing_disk_contents() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let raw = gzip(&noise(1842).repeat(4));
    let (mut image, expected) = scatter(&raw, &[(0, 0), (1, 3), (2, 7)], 512);
    image.resize(64 << 10, 0x3a);
    fs::write(&path, image)?;
    let (stats, hits) = scan(&path, None, &options("gz"))?;
    assert_eq!(stats.fragmented, 1, "{stats:?}");
    assert_eq!(hits[0].fragments, expected);
    Ok(())
}

#[test]
fn reordered_ogg_chain_repairs_a_page_header_and_separate_payloads() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    // First page ends at byte 502. The second page header crosses
    // block 1 and its body is split again at block 2.
    let raw = ogg_pages(&[473, 1315, 1493, 256]);
    let (image, expected) = scatter(&raw, &[(0, 0), (1, 6), (2, 1), (4, 8)], 512);
    fs::write(&path, image)?;
    let (stats, hits) = scan(&path, None, &options("ogg"))?;
    assert_eq!(stats.fragmented, 1, "{stats:?}");
    assert_eq!(hits[0].fragments, expected);
    Ok(())
}

#[test]
fn explicit_image_maps_check_compressed_content() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    for (key, good) in [("png", png(&[], 600)), ("jpg", jpeg())] {
        let image = dir.path().join(key);
        let chunks = [
            Fragment {
                offset: 0,
                size: 17,
            },
            Fragment {
                offset: 17,
                size: good.len() as u64 - 17,
            },
        ];
        let check = rescue::assembly::Checks {
            format: Some(key),
            ..Default::default()
        };
        fs::write(&image, &good)?;
        let dst = image.with_extension("ok");
        rescue::assembly::assemble(&image, &dst, &chunks, check, &Cancel::default())?;
        assert_eq!(fs::read(dst)?, good);
        let mut bad = good.clone();
        if key == "png" {
            // Increase width and recompute the header CRC. Pixel count now disagrees.
            bad[19] += 1;
            let crc = crc32fast::hash(&bad[12..29]).to_be_bytes();
            bad[29..33].copy_from_slice(&crc);
        } else {
            let restart = bad
                .windows(2)
                .position(|pair| pair == [0xff, 0xd0])
                .unwrap();
            bad[restart - 1] = 0xaa;
        }
        fs::write(&image, bad)?;
        let dst = image.with_extension("bad");
        assert!(
            rescue::assembly::assemble(&image, &dst, &chunks, check, &Cancel::default()).is_err()
        );
        assert!(!dst.exists());
    }
    Ok(())
}

#[test]
fn resuming_a_fragmented_file_preserves_gap_hits_and_nested_coverage() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let small = png(&[], 8);
    let mut extra = noise(2300);
    extra[1600..1600 + small.len()].copy_from_slice(&small);
    let outer = png(&extra, 12);
    let mut foreign = vec![0; 512];
    foreign[16..16 + small.len()].copy_from_slice(&small);
    fs::write(&path, gap(&outer, 1024, &foreign))?;
    for embedded in [true, false] {
        let opts = Options {
            embedded,
            ..options("png")
        };
        let old = tmp.path().join(format!("old{embedded}"));
        let out = tmp.path().join(format!("out{embedded}"));
        let cancel = Cancel::default();
        let interrupted = run(&path, Some(&old), &opts, &cancel, |e| {
            if matches!(e, Event::Found(_)) {
                cancel.cancel();
            }
        })?;
        assert!(interrupted.cancelled && interrupted.fragmented == 1);
        let mut offsets = vec![];
        let stats = rescue::resume_targeted(
            &path,
            &old,
            &out,
            &opts,
            &[],
            &[],
            &Cancel::default(),
            |e| {
                if let Event::Found(f) = e {
                    offsets.push(f.offset);
                }
            },
        )?;
        assert_eq!(stats.fragmented, 1);
        assert_eq!(offsets.len(), if embedded { 3 } else { 2 });
        assert_eq!(offsets[..2], [0, 1040]);
        assert_eq!(
            fs::read(out.join("f0000000000000000.fragmented.png"))?,
            outer
        );
        assert!(verify(&out)?.ok());
    }
    Ok(())
}

#[test]
fn recover_when_the_header_occupies_the_last_physical_block() -> io::Result<()> {
    use sha2::{Digest, Sha256};
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let random = noise(2917);
    let redundant = noise(1800).repeat(4);
    for (i, (key, raw)) in [
        ("png", png(&[], 600)),
        ("png", png(&[], 8201)),
        ("ogg", ogg()),
        ("gz", gzip(&random)),
        ("zip", zip(&random, false)),
        ("zip", zip(&random, true)),
        ("gz", gzip(&redundant)),
        ("zip", zip(&redundant, true)),
        ("jpg", jpeg()),
    ]
    .into_iter()
    .enumerate()
    {
        let dst = tmp.path().join(i.to_string());
        let head = raw.len().div_ceil(512) - 1;
        let (image, mut expected) = scatter(&raw, &[(0, head), (1, 0)], 512);
        // The header is in the very last sector, off the image and range grids.
        let disk = [&[7; 121][..], &image, &[9; 512]].concat();
        fs::write(&path, &disk)?;
        for r in &mut expected {
            r.offset += 121;
        }
        let opts = Options {
            offset: 90,
            length: Some(31 + image.len() as u64),
            max_file_size: raw.len() as u64,
            max_output_bytes: raw.len() as u64,
            ..options(key)
        };
        let (stats, hits) = scan(&path, Some(&dst), &opts)?;
        assert_eq!(
            (stats.files, stats.fragmented),
            (1, 1),
            "{key} {i} {stats:?} {hits:?}"
        );
        let found = &hits[0];
        assert_eq!(found.fragments, expected);
        assert_eq!(found.offset, expected[0].offset);
        assert_eq!(found.size, raw.len() as u64);
        assert_eq!(
            found.sha256.as_deref(),
            Some(format!("{:x}", Sha256::digest(&raw)).as_str())
        );
        assert_eq!(fs::read(dst.join(found.filename.as_ref().unwrap()))?, raw);
        assert!(verify(&dst)?.ok());
        assert_eq!(fs::read(&path)?, disk);
        let (_, dry) = scan(
            &path,
            None,
            &Options {
                threads: 1,
                chunk_size: 65536,
                ..opts.clone()
            },
        )?;
        assert_eq!(dry[0].fragments, expected);
        for shorter in [
            Options {
                offset: 122,
                length: Some(image.len() as u64 - 1),
                ..opts.clone()
            },
            Options {
                length: Some(30 + image.len() as u64),
                ..opts.clone()
            },
            Options {
                max_file_size: raw.len() as u64 - 1,
                ..opts
            },
        ] {
            assert_eq!(scan(&path, None, &shorter)?.0.fragmented, 0, "{key} {i}");
        }
        // A valid tail on both sides of the signature must never be resolved
        // by the direction tried first, even with identical output hashes.
        let mut ambiguous = image;
        ambiguous.extend([0x77; 512]);
        ambiguous.extend(&raw[512..]);
        fs::write(&path, &ambiguous)?;
        let (stats, files) = scan(&path, None, &options(key))?;
        assert_eq!(stats.fragment_ambiguous, 1, "{key} {i} {stats:?} {files:?}");
        assert!(files.is_empty(), "{key} {i} {files:?}");
    }
    Ok(())
}

#[test]
fn multiple_jumps_cross_the_header_in_both_directions() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let random = noise(2917);
    let redundant = noise(1800).repeat(4);
    for (i, (key, raw)) in [
        ("png", png(&[], 3255)),
        ("ogg", ogg()),
        ("gz", gzip(&random)),
        ("zip", zip(&random, false)),
        ("zip", zip(&random, true)),
        ("gz", gzip(&redundant)),
        ("zip", zip(&redundant, true)),
        ("jpg", jpeg()),
    ]
    .into_iter()
    .enumerate()
    {
        let starts: &[(usize, usize)] = if raw.len() > 2500 {
            &[(0, 5), (1, 3), (2, 6), (4, 0)]
        } else {
            &[(0, 2), (1, 0), (2, 3)]
        };
        let (image, mut expected) = scatter(&raw, starts, 512);
        fs::write(&path, [&[1; 89][..], &image].concat())?;
        for r in &mut expected {
            r.offset += 89;
        }
        let opts = Options {
            offset: 23,
            max_file_size: raw.len() as u64,
            ..options(key)
        };
        let dst = tmp.path().join(i.to_string());
        let (stats, files) = scan(&path, Some(&dst), &opts)?;
        assert_eq!(stats.fragmented, 1, "{key} {i} {stats:?} {files:?}");
        assert_eq!(files[0].fragments, expected);
        assert_eq!(
            fs::read(dst.join(files[0].filename.as_ref().unwrap()))?,
            raw
        );
        assert!(verify(&dst)?.ok());
    }
    Ok(())
}

#[test]
fn early_runs_obey_the_jump_radius_and_the_selected_free_extent() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let raw = png(&[], 695);
    for distance in [64, 65] {
        let (image, _) = scatter(&raw, &[(0, distance - 1), (1, 0)], 512);
        fs::write(&path, image)?;
        let (stats, _) = scan(&path, None, &options("png"))?;
        assert_eq!(stats.fragmented, u64::from(distance == 64));
    }

    // FAT12 data starts at sector 3. Initially the two free pieces are
    // separated by an allocated cluster at sector 5.
    let mut disk = vec![0; 12 * 512];
    disk[11..24].copy_from_slice(&[0, 2, 1, 1, 0, 1, 16, 0, 12, 0, 0xf8, 1, 0]);
    disk[510..512].copy_from_slice(&[0x55, 0xaa]);
    disk[512..520].copy_from_slice(&[0xf8, 255, 255, 255, 15, 0, 255, 15]);
    disk[6 * 512..7 * 512].copy_from_slice(&raw[..512]);
    disk[4 * 512..4 * 512 + raw.len() - 512].copy_from_slice(&raw[512..]);
    fs::write(&path, &disk)?;
    assert_eq!(scan(&path, None, &options("png"))?.0.fragmented, 1);
    let opts = Options {
        unallocated: true,
        ..options("png")
    };
    assert!(scan(&path, None, &opts)?.1.is_empty());
    disk[518..520].fill(0);
    fs::write(&path, &disk)?;
    let dst = tmp.path().join("recovered");
    let (stats, hits) = scan(&path, Some(&dst), &opts)?;
    assert_eq!((stats.fragmented, stats.skipped_allocated), (1, 4 * 512));
    assert_eq!(hits[0].fragments[1].offset, 4 * 512);
    assert!(verify(&dst)?.ok());
    let output = tmp.path().join("remaining");
    let report = rescue::remaining(&path, &dst, &output, &Cancel::default())?;
    assert_eq!(report.carved_bytes, raw.len() as u64);
    assert_eq!(fs::read(output)?, vec![0; 8 * 512 - raw.len()]);
    // Allocating the sector containing the tail also rules out the join.
    disk[516] = 255;
    disk[517] = 255;
    fs::write(&path, disk)?;
    assert!(scan(&path, None, &opts)?.1.is_empty());
    Ok(())
}

#[test]
fn earlier_and_later_runs_survive_replay_verification_and_export() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let nested = png(&[], 8);
    let mut extra = noise(2120);
    extra[1070..1070 + nested.len()].copy_from_slice(&nested);
    let raw = png(&extra, 8);
    let (mut image, mut expected) = scatter(&raw, &[(0, 4), (1, 0), (2, 6), (3, 1)], 512);
    // Ordinary files both before and after the fragmented header remain
    // eligible, whereas the nested file in block six is suppressed.
    for offset in [3 * 512, 5 * 512] {
        image[offset..offset + nested.len()].copy_from_slice(&nested);
    }
    fs::write(&path, [&[3; 512][..], &image].concat())?;
    for r in &mut expected {
        r.offset += 512;
    }
    let opts = Options {
        offset: 512,
        ..options("png")
    };
    let old = tmp.path().join("old");
    let out = tmp.path().join("out");
    let cancel = Cancel::default();
    let stats = run(&path, Some(&old), &opts, &cancel, |e| {
        if matches!(e, Event::Found(ref f) if !f.fragments.is_empty()) {
            cancel.cancel();
        }
    })?;
    assert!(
        stats.cancelled && stats.files == 2 && stats.fragmented == 1,
        "{stats:?}"
    );
    let mut files = vec![];
    let cancel = Cancel::default();
    let resumed = Options {
        threads: 1,
        chunk_size: 65536,
        ..opts
    };
    let stats = rescue::resume_targeted(&path, &old, &out, &resumed, &[], &[], &cancel, |e| {
        if let Event::Found(f) = e {
            files.push(f);
        }
    })?;
    assert_eq!((stats.files, stats.fragmented), (3, 1));
    assert_eq!(files[1].fragments, expected);
    assert_eq!(
        fs::read(out.join(files[1].filename.as_ref().unwrap()))?,
        raw
    );
    assert!(verify(&out)?.ok());
    let report = tmp.path().join("report.xml");
    assert_eq!(rescue::dfxml(&out, &report, &cancel)?, 3);
    let xml = fs::read_to_string(report)?;
    let mut logical = 0;
    let mut rows = xml.as_str();
    for run in &expected {
        let row = format!(
            "file_offset=\"{logical}\" img_offset=\"{}\" len=\"{}\"",
            run.offset, run.size
        );
        rows = rows
            .split_once(&row)
            .expect("missing ordered DFXML byte run")
            .1;
        logical += run.size;
    }
    let left = tmp.path().join("remaining");
    let report = rescue::remaining(&path, &out, &left, &cancel)?;
    assert_eq!(report.carved_bytes, (raw.len() + nested.len() * 2) as u64);
    assert_eq!(
        fs::read(left)?,
        vec![0x55; image.len() - report.carved_bytes as usize]
    );

    // An otherwise aligned and nonoverlapping early run outside the
    // selected range must fail verification and both exports.
    files[1].fragments[1].offset = 0;
    let mut bytes = Vec::new();
    for f in files {
        serde_json::to_writer(&mut bytes, &f)?;
        bytes.push(b'\n');
    }
    fs::write(out.join("manifest.jsonl"), bytes)?;
    assert!(!verify(&out)?.ok());
    assert!(rescue::dfxml(&out, &tmp.path().join("invalid.xml"), &cancel).is_err());
    assert!(rescue::remaining(&path, &out, &tmp.path().join("invalid"), &cancel).is_err());
    Ok(())
}

#[test]
fn densely_shuffled_checksum_records_recover_ten_successive_jumps() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let random = noise(10 * 512 + 90);
    let starts: Vec<_> = [7, 4, 0, 6, 3, 9, 5, 1, 10, 8, 2]
        .into_iter()
        .enumerate()
        .collect();
    for (i, (key, raw)) in [
        ("png", png(&random, 8)),
        ("ogg", ogg_pages(&[random.len(), 32])),
        ("gz", gzip(&random)),
        ("zip", zip(&random, false)),
        ("zip", zip(&random, true)),
    ]
    .into_iter()
    .enumerate()
    {
        let (image, mut expected) = scatter(&raw, &starts, 512);
        for run in &mut expected {
            run.offset += 173;
        }
        fs::write(&path, [&[0x22; 173][..], &image].concat())?;
        let opts = Options {
            offset: 54,
            max_file_size: raw.len() as u64,
            ..options(key)
        };
        let out = tmp.path().join(i.to_string());
        let (stats, files) = scan(&path, Some(&out), &opts)?;
        assert_eq!(
            (stats.fragmented, stats.fragment_limited),
            (1, 0),
            "{key} {i} {stats:?} {files:?}"
        );
        assert_eq!(files[0].fragments, expected);
        assert_eq!(
            fs::read(out.join(files[0].filename.as_ref().unwrap()))?,
            raw
        );
        assert!(verify(&out)?.ok());
    }
    Ok(())
}

#[test]
fn dense_checksum_orders_must_be_disjoint_unique_and_fully_valid() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let starts: Vec<_> = [5, 7, 0, 4, 1, 6, 2, 8, 3]
        .into_iter()
        .enumerate()
        .collect();
    let mut data = noise(8 * 512 + 16);
    let raw = png(&data, 8);
    let (mut image, _) = scatter(&raw, &starts, 512);
    image.extend(&raw[512..1024]);
    fs::write(&path, image)?;
    let (stats, files) = scan(&path, None, &options("png"))?;
    assert!(files.is_empty());
    assert_eq!(stats.fragment_ambiguous, 1, "{stats:?}");

    // Supplying just one physical copy of a repeated logical block must
    // never allow the two checksum halves to consume that same block twice.
    data.copy_within(512 - 41..1024 - 41, 6 * 512 - 41);
    let raw = png(&data, 8);
    let (mut image, _) = scatter(&raw, &starts, 512);
    image[2 * 512..3 * 512].fill(0x33);
    fs::write(&path, image)?;
    assert!(scan(&path, None, &options("png"))?.1.is_empty());

    let (mut image, _) = scatter(&raw, &starts, 512);
    // The damaged ancillary record has a valid reconstruction, while
    // the IDAT CRC after it is corrupt.
    image[3 * 512 + raw.len() % 512 - 14] ^= 1;
    fs::write(&path, image)?;
    assert!(scan(&path, None, &options("png"))?.1.is_empty());
    Ok(())
}

#[test]
fn dense_orders_handle_full_last_blocks_and_a_crc_on_its_own_block() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let starts: Vec<_> = [4, 7, 0, 5, 1, 6, 3, 2, 8]
        .into_iter()
        .enumerate()
        .collect();
    for (key, block, raw) in [
        // The final partial unit starts exactly at the CRC field.
        ("png", 4096, png(&noise(8 * 4096 - 41), 8)),
        // The payload fills a whole final unit. The ZIP directory follows it.
        ("zip", 512, zip(&noise(9 * 512 - 31), false)),
    ] {
        let (disk, expected) = scatter(&raw, &starts, block);
        fs::write(&path, &disk)?;
        let opts = Options {
            fragment_block_size: block as u64,
            ..options(key)
        };
        let (stats, files) = scan(&path, None, &opts)?;
        assert_eq!(stats.fragmented, 1, "{key} {stats:?}");
        assert_eq!(files[0].fragments, expected);
    }
    Ok(())
}

fn indirect_block() -> Vec<u8> {
    let mut block = vec![0; 512];
    for n in 0..8 {
        block[4 * n..4 * n + 4].copy_from_slice(&(23 + n as u32).to_le_bytes());
    }
    block
}

fn indirect_options(key: &str) -> Options {
    Options {
        fragments: false,
        mode_ext2: true,
        ..options(key)
    }
}

#[test]
fn indirect_recovers_validated_payloads_with_absolute_runs() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let block = indirect_block();
    let data = noise(13_000);
    for (i, (key, raw)) in [
        ("png", png(&[], 13_000)),
        ("ogg", ogg_pages(&[7000, 6000])),
        ("gz", gzip(&data)),
        ("zip", zip(&data, false)),
        ("zip", zip(&data, true)),
        ("jpg", gray_jpeg(4096)),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = tmp.path().join(format!("indirect_{i}"));
        let mut image = vec![0x55; 201];
        // Deliberately put a second join away from the first.
        image.extend(gap(&gap(&raw, 8192, &block), 6144, &block));
        fs::write(&path, &image)?;
        let opts = Options {
            offset: 201,
            max_file_size: raw.len() as u64,
            max_output_bytes: raw.len() as u64,
            ..indirect_options(key)
        };
        let (stats, hits) = scan(&path, Some(&dir), &opts)?;
        assert_eq!(
            (stats.files, stats.fragmented),
            (1, 1),
            "{key} {stats:?} {hits:?}"
        );
        assert_eq!(stats.fragment_block_size, 512);
        assert_eq!(
            hits[0].fragments,
            [
                Fragment {
                    offset: 201,
                    size: 6144
                },
                Fragment {
                    offset: 201 + 6144 + 512,
                    size: 2048
                },
                Fragment {
                    offset: 201 + 8192 + 1024,
                    size: raw.len() as u64 - 8192
                },
            ]
        );
        assert_eq!(fs::read(dir.join(hits[0].filename.as_ref().unwrap()))?, raw);
        assert_eq!(fs::read(&path)?, image);
        assert!(verify(&dir)?.ok());
        let (_, dry) = scan(&path, None, &opts)?;
        assert_eq!(hits[0].fragments, dry[0].fragments);
        let short = Options {
            length: Some((image.len() - 202) as u64),
            ..opts.clone()
        };
        assert_eq!(scan(&path, None, &short)?.0.fragmented, 0, "{key}");
        let small = Options {
            max_file_size: opts.max_file_size - 1,
            ..opts
        };
        assert_eq!(scan(&path, None, &small)?.0.fragmented, 0, "{key}");
    }
    Ok(())
}

#[test]
fn indirect_requires_pointer_pattern_validation_and_unique_mapping() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let block = indirect_block();
    let opts = indirect_options("png");
    let raw = png(&noise(10_000), 8);
    let mut bad = block.clone();
    bad[9] = 11;
    for image in [
        gap(&raw, 11 * 512, &block),
        gap(&raw, 12 * 512, &bad),
        gap(&raw, 12 * 512, &[0; 512]),
    ] {
        fs::write(&path, image)?;
        assert_eq!(scan(&path, None, &opts)?.0.files, 0);
    }
    // Data coincidentally resembling metadata must survive. Two adjacent
    // identical copies offer two possible addresses for the same bytes.
    let mut payload = noise(10_000);
    payload[6144 - 41..6656 - 41].copy_from_slice(&block);
    let raw = png(&payload, 8);
    fs::write(&path, &raw)?;
    let out = tmp.path().join("intact");
    let (_, hits) = scan(&path, Some(&out), &opts)?;
    assert!(hits[0].fragments.is_empty());
    assert_eq!(fs::read(out.join(hits[0].filename.as_ref().unwrap()))?, raw);
    fs::write(&path, gap(&raw, 6144, &block))?;
    let (stats, _) = scan(&path, None, &opts)?;
    assert_eq!((stats.files, stats.fragment_ambiguous), (0, 1));
    // A custom estimate has no payload validator. Keep all physical bytes.
    let sig = tmp.path().join("custom.sig");
    fs::write(&sig, "rawx 0 \"indirect-test\"\n")?;
    let data = [b"indirect-test".as_slice(), &noise(7000)].concat();
    let image = gap(&data, 6144, &block);
    fs::write(&path, &image)?;
    let out = tmp.path().join("custom");
    let opts = Options {
        signature_file: Some(sig),
        ..indirect_options("custom")
    };
    let (_, hits) = scan(&path, Some(&out), &opts)?;
    assert_eq!(hits[0].integrity, Integrity::Estimated);
    assert!(hits[0].fragments.is_empty());
    assert_eq!(
        fs::read(out.join(hits[0].filename.as_ref().unwrap()))?,
        image
    );
    Ok(())
}

#[test]
fn indirect_work_limit_and_optional_general_fragment_fallback() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("image");
    let opts = indirect_options("png");
    // More plausible first omissions than can fit in a complete frontier.
    let png_data = png(&noise(150_000), 8);
    fs::write(&path, gap(&png_data, 6144, &indirect_block().repeat(257)))?;
    let (stats, _) = scan(&path, None, &opts)?;
    assert_eq!((stats.files, stats.fragment_limited), (0, 1));

    let bytes = gap(&png(&noise(9000), 8), 6144, &noise(512));
    fs::write(&path, &bytes)?;
    assert_eq!(scan(&path, None, &opts)?.0.files, 0);
    let opts = rescue::photorec_cmd::parse(
        "partition_none,fileopt,everything,disable,png,enable,options,mode_ext2,paranoid_bf,search",
    )?
    .resolve(&path, 512, &Cancel::default())?;
    assert!(opts.mode_ext2 && opts.fragments);
    assert_eq!(scan(&path, None, &opts)?.0.fragmented, 1);
    Ok(())
}
