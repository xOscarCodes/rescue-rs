//! CRC search over separated allocation units. Use a fixed off-grid source
//! and an independently generated stored DEFLATE member.
use rescue::{Cancel, Event, Finding, Fragment, Options, Stats, run, verify};
use std::{fs, io, path::Path};

const BASE: usize = 89;

fn bytes(n: usize) -> Vec<u8> {
    let mut x = 0x1828_45abu32;
    (0..n)
        .map(|_| {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            (x >> 24) as u8
        })
        .collect()
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let n = u16::try_from(data.len()).unwrap();
    let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255, 1];
    out.extend(n.to_le_bytes());
    out.extend((!n).to_le_bytes());
    out.extend(data);
    out.extend(crc32fast::hash(data).to_le_bytes());
    out.extend(u32::from(n).to_le_bytes());
    out
}

fn scatter(raw: &[u8], order: &[usize], block: usize) -> (Vec<u8>, Vec<Fragment>) {
    assert_eq!(raw.len().div_ceil(block), order.len());
    let mut disk = bytes(BASE + (order.iter().max().unwrap() + 1) * block);
    let mut runs: Vec<Fragment> = Vec::new();
    for (part, &sector) in raw.chunks(block).zip(order) {
        let pos = BASE + sector * block;
        disk[pos..pos + part.len()].copy_from_slice(part);
        if let Some(last) = runs.last_mut()
            && last.offset + last.size == pos as u64
        {
            last.size += part.len() as u64;
        } else {
            runs.push(Fragment {
                offset: pos as u64,
                size: part.len() as u64,
            });
        }
    }
    if runs.len() == 1 {
        runs.clear();
    }
    (disk, runs)
}

fn options(block: usize) -> Options {
    Options {
        offset: 51,
        threads: 1,
        fragments: true,
        formats: vec!["gz".into()],
        fragment_block_size: block as u64,
        ..Options::default()
    }
}

fn scan(disk: &[u8], opts: &Options, dest: Option<&Path>) -> io::Result<(Stats, Vec<Finding>)> {
    let image = tempfile::NamedTempFile::new()?;
    fs::write(image.path(), disk)?;
    let mut hits = Vec::new();
    let stats = run(image.path(), dest, opts, &Cancel::default(), |event| {
        if let Event::Found(f) = event {
            hits.push(f);
        }
    })?;
    Ok((stats, hits))
}

#[test]
fn every_adjacent_and_scattered_order_has_the_expected_physical_runs() -> io::Result<()> {
    let original = gzip(&bytes(1730));
    for cells in [[6, 7, 8, 9], [1, 12, 38, 63]] {
        let mut count = 0;
        for a in cells {
            for b in cells.into_iter().filter(|s| *s != a) {
                for c in cells.into_iter().filter(|s| *s != a && *s != b) {
                    let d = cells.into_iter().find(|s| ![a, b, c].contains(s)).unwrap();
                    let order = [a, b, c, d];
                    let (disk, runs) = scatter(&original, &order, 512);
                    let (stats, hits) = scan(&disk, &options(512), None)?;
                    assert_eq!(
                        (stats.files, stats.fragment_limited),
                        (1, 0),
                        "{order:?} {stats:?}"
                    );
                    assert_eq!(hits[0].fragments, runs, "{order:?}");
                    assert_eq!(hits[0].size, original.len() as u64);
                    count += 1;
                }
            }
        }
        assert_eq!(count, 24);
    }
    Ok(())
}

#[test]
fn duplicate_corrupt_or_reused_units_do_not_produce_an_output() -> io::Result<()> {
    let mut data = bytes(1647);
    let opts = options(512);
    // The first copy is local. The other needs the wider radius, but the
    // same number of jumps. Equal output hashes do not resolve the tie.
    let (mut disk, _) = scatter(&gzip(&data), &[5, 10, 7, 12], 512);
    disk.resize(BASE + 64 * 512, 0xa5);
    disk.copy_within(BASE + 10 * 512..BASE + 11 * 512, BASE + 60 * 512);
    let (stats, hits) = scan(&disk, &opts, None)?;
    assert_eq!(stats.fragment_ambiguous, 1, "{stats:?}");
    assert!(hits.is_empty());

    let (mut disk, _) = scatter(&gzip(&data), &[4, 59, 20, 47], 512);
    disk[BASE + 59 * 512 + 31] ^= 1;
    let (stats, hits) = scan(&disk, &opts, None)?;
    assert!(hits.is_empty());
    assert_eq!(stats.fragment_limited, 0);

    // CRC would pass if both halves could consume the same block.
    data.copy_within(512 - 15..1024 - 15, 1024 - 15);
    let (mut disk, _) = scatter(&gzip(&data), &[4, 59, 20, 47], 512);
    disk[BASE + 20 * 512..BASE + 21 * 512].fill(0xa5);
    assert!(scan(&disk, &opts, None)?.1.is_empty());
    Ok(())
}

#[test]
fn forward_cache_edge_and_partial_tail_respect_logical_and_physical_limits() -> io::Result<()> {
    let block = 4096;
    let original = gzip(&bytes(3 * block + 811));
    // End of the final unit's search window, on a disk with unused space
    // on both sides. The offset of the last slot exceeds 127.
    let (mut disk, runs) = scatter(&original, &[70, 95, 119, 137], block);
    let len = BASE + 137 * block + original.len() % block;
    disk.resize(len + block, 0xa5);
    let opts = Options {
        max_file_size: original.len() as u64,
        ..options(block)
    };
    let dst = tempfile::tempdir()?;
    let out = dst.path().join("out");
    let (stats, hits) = scan(&disk, &opts, Some(&out))?;
    assert_eq!(stats.fragmented, 1, "{stats:?}");
    assert_eq!(hits[0].fragments, runs);
    assert_eq!(
        fs::read(out.join(hits[0].filename.as_ref().unwrap()))?,
        original
    );
    assert!(verify(&out)?.ok());
    assert_eq!(scan(&disk[..len], &opts, None)?.1[0].fragments, runs);
    assert!(
        scan(
            &disk,
            &Options {
                length: Some(len as u64 - opts.offset - 1),
                ..opts.clone()
            },
            None
        )?
        .1
        .is_empty()
    );
    assert!(
        scan(
            &disk,
            &Options {
                max_file_size: original.len() as u64 - 1,
                ..opts
            },
            None
        )?
        .1
        .is_empty()
    );
    Ok(())
}

#[test]
fn two_jumps_cannot_cross_the_cache_in_one_step() -> io::Result<()> {
    let original = gzip(&bytes(1150));
    for (middle, ok) in [(65, true), (66, false)] {
        let (disk, runs) = scatter(&original, &[31, middle, 2], 512);
        let (stats, hits) = scan(&disk, &options(512), None)?;
        assert_eq!(stats.fragmented, u64::from(ok), "{middle} {stats:?}");
        if ok {
            assert_eq!(hits[0].fragments, runs)
        }
    }
    Ok(())
}

#[test]
fn fallback_expands_the_pool_for_four_to_six_trailing_units() -> io::Result<()> {
    for order in [
        &[0, 30, 7, 20, 42][..],
        &[0, 20, 4, 18, 2, 12],
        &[0, 14, 1, 11, 3, 15, 5],
    ] {
        let original = gzip(&bytes(512 * order.len() - 118));
        let (disk, runs) = scatter(&original, order, 512);
        let (stats, hits) = scan(&disk, &options(512), None)?;
        assert_eq!(stats.fragmented, 1, "{order:?} {stats:?}");
        assert_eq!(hits[0].fragments, runs);
    }
    Ok(())
}

fn png(width: u32, valid: bool) -> io::Result<Vec<u8>> {
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write;
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
        out.extend((body.len() as u32).to_be_bytes());
        let pos = out.len();
        out.extend(kind);
        out.extend(body);
        out.extend(crc32fast::hash(&out[pos..]).to_be_bytes());
    }
    let mut header = width.to_be_bytes().to_vec();
    header.extend([0, 0, 0, 1, 8, 0, 0, 0, 0]);
    let mut z = ZlibEncoder::new(Vec::new(), Compression::none());
    z.write_all(&[0])?;
    z.write_all(&bytes(width as usize))?;
    let mut pixels = z.finish()?;
    // Preserve both chunk CRCs even when damaging the zlib checksum.
    if !valid {
        *pixels.last_mut().unwrap() ^= 1;
    }
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut png, b"IHDR", &header);
    for part in pixels.chunks(1700) {
        chunk(&mut png, b"IDAT", part);
    }
    chunk(&mut png, b"IEND", &[]);
    Ok(png)
}

#[test]
fn two_damaged_png_records_still_require_a_valid_pixel_stream() -> io::Result<()> {
    for valid in [true, false] {
        let png = png(3380, valid)?;
        let (disk, runs) = scatter(&png, &[14, 63, 4, 42, 1, 60, 24], 512);
        let opts = Options {
            formats: vec!["png".into()],
            ..options(512)
        };
        let (stats, hits) = scan(&disk, &opts, None)?;
        assert_eq!(
            (stats.files, stats.fragment_limited),
            (u64::from(valid), 0),
            "{stats:?}"
        );
        if valid {
            assert_eq!(hits[0].fragments, runs);
        }
    }
    Ok(())
}

#[test]
fn noisy_failed_searches_share_a_budget_and_leave_intact_files_visible() -> io::Result<()> {
    let original = png(1630, true)?;
    let opts = Options {
        formats: vec!["png".into()],
        ..options(512)
    };
    let mut disk = bytes(220 * 512);
    let intact = disk.len();
    disk.extend(&original);
    // Repeated good headers point into unrelated sectors. Every damaged
    // candidate sees the full search window and no matching continuation.
    for sector in 70..134 {
        disk[sector * 512..(sector + 1) * 512].copy_from_slice(&original[..512]);
    }
    let (stats, hits) = scan(&disk, &opts, None)?;
    assert!(
        stats.fragment_limited > 0 && stats.fragment_limited < 64,
        "{stats:?}"
    );
    assert_eq!(stats.files, 1, "{stats:?}");
    assert_eq!(hits[0].offset, intact as u64);
    assert!(hits[0].fragments.is_empty());
    Ok(())
}
