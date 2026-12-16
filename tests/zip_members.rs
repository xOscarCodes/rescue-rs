//! Synthetic classic ZIPs. Each test knows the exact logical and physical bytes.
use flate2::{Compression, write::DeflateEncoder};
use rescue::{Cancel, Event, Finding, Fragment, Integrity, Options, Stats, run, verify};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
};

fn noise(mut x: u32, n: usize) -> Vec<u8> {
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

// The central directory is deliberately in reverse order.
fn archive(entries: &[(usize, bool, bool)]) -> Vec<u8> {
    let mut data = Vec::new();
    let mut directory = Vec::new();
    for (i, &(size, deflate, descriptor)) in entries.iter().enumerate() {
        let start = data.len() as u32;
        let name = b'A' + i as u8;
        let mut original = noise(i as u32 + 42, size);
        let bytes = if deflate {
            original = original.repeat(3);
            let mut z = DeflateEncoder::new(Vec::new(), Compression::default());
            z.write_all(&original).unwrap();
            z.finish().unwrap()
        } else {
            original.clone()
        };
        let mut local = [0; 30];
        local[..4].copy_from_slice(b"PK\x03\x04");
        local[4] = 20;
        local[6] = u8::from(descriptor) * 8;
        local[8] = u8::from(deflate) * 8;
        local[26] = 1;
        let mut sizes = [0; 12];
        sizes[..4].copy_from_slice(&crc32fast::hash(&original).to_le_bytes());
        sizes[4..8].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
        sizes[8..].copy_from_slice(&(original.len() as u32).to_le_bytes());
        if !descriptor {
            local[14..26].copy_from_slice(&sizes);
        }
        data.extend(local);
        data.push(name);
        data.extend(bytes);
        if descriptor {
            data.extend(b"PK\x07\x08");
            data.extend(sizes);
        }
        let mut h = [0; 47];
        h[..4].copy_from_slice(b"PK\x01\x02");
        h[6..32].copy_from_slice(&local[4..]);
        h[16..28].copy_from_slice(&sizes);
        h[42..46].copy_from_slice(&start.to_le_bytes());
        h[46] = name;
        directory.push(h);
    }
    let start = data.len() as u32;
    let count = directory.len() as u16;
    data.extend(directory.into_iter().rev().flatten());
    data.extend(b"PK\x05\x06\0\0\0\0");
    data.extend(count.to_le_bytes());
    data.extend(count.to_le_bytes());
    data.extend((47 * u32::from(count)).to_le_bytes());
    data.extend(start.to_le_bytes());
    data.extend([0, 0]);
    data
}

const PREFIX: usize = 73;

fn scatter(raw: &[u8], unit: usize, slots: &[usize]) -> (Vec<u8>, Vec<Fragment>) {
    let mut disk = vec![0xa5; PREFIX + (slots.iter().max().unwrap() + 1) * unit];
    let mut runs: Vec<Fragment> = Vec::new();
    assert_eq!(raw.len().div_ceil(unit), slots.len());
    for (&slot, block) in slots.iter().zip(raw.chunks(unit)) {
        let pos = PREFIX + slot * unit;
        let part = &mut disk[pos..pos + block.len()];
        assert!(part.iter().all(|&b| b == 0xa5));
        part.copy_from_slice(block);
        if let Some(last) = runs.last_mut()
            && last.offset + last.size == pos as u64
        {
            last.size += block.len() as u64;
        } else {
            runs.push(Fragment {
                offset: pos as u64,
                size: block.len() as u64,
            });
        }
    }
    (disk, runs)
}

fn scan(
    disk: &[u8],
    unit: usize,
    max: usize,
    save: bool,
) -> io::Result<(Stats, Vec<Finding>, Vec<u8>)> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("disk.img");
    let dst = tmp.path().join("recovered");
    fs::write(&src, disk)?;
    let mut files = Vec::new();
    let opts = Options {
        formats: vec!["zip".into()],
        fragments: true,
        fragment_block_size: unit as u64,
        max_file_size: max as u64,
        offset: 29,
        threads: 2,
        chunk_size: 317,
        ..Options::default()
    };
    let stats = run(
        &src,
        save.then_some(dst.as_path()),
        &opts,
        &Cancel::default(),
        |e| {
            if let Event::Found(f) = e {
                files.push(f);
            }
        },
    )?;
    let mut data = Vec::new();
    if save {
        assert!(verify(&dst)?.ok());
        if let Some(hit) = files.first() {
            data = fs::read(dst.join(hit.filename.as_ref().unwrap()))?;
        }
    }
    assert_eq!(fs::read(&src)?, disk);
    Ok((stats, files, data))
}

fn exact(raw: &[u8], unit: usize, slots: &[usize]) -> io::Result<()> {
    let (disk, expected) = scatter(raw, unit, slots);
    exact_image(raw, unit, &disk, expected)
}

fn exact_image(raw: &[u8], unit: usize, disk: &[u8], expected: Vec<Fragment>) -> io::Result<()> {
    let (stats, files, data) = scan(disk, unit, raw.len(), true)?;
    assert_eq!(
        (stats.files, stats.fragmented),
        (1, 1),
        "{stats:?} {files:?}"
    );
    assert_eq!(files[0].fragments, expected);
    assert_eq!(files[0].integrity, Integrity::Structural);
    assert_eq!(files[0].sha256, Some(format!("{:x}", Sha256::digest(raw))));
    assert_eq!(data, raw);
    let (_, dry, _) = scan(disk, unit, raw.len(), false)?;
    assert_eq!(dry[0].fragments, expected);
    assert_eq!(scan(disk, unit, raw.len() - 1, false)?.0.fragmented, 0);
    Ok(())
}

#[test]
fn checks_each_payload_and_reordered_central_directory() -> io::Result<()> {
    for descriptor in [false, true] {
        let raw = archive(&[
            (935, false, descriptor),
            (930, true, descriptor),
            (932, false, descriptor),
        ]);
        exact(&raw, 512, &[8, 10, 11, 13, 14, 16, 17])?;
        exact(&raw, 512, &[12, 7, 3, 6, 9, 0, 4])?;
    }
    Ok(())
}

#[test]
fn multiple_splits_per_member_and_directory() -> io::Result<()> {
    let raw = archive(&[
        (1780, false, false),
        (1230, true, false),
        (915, false, false),
    ]);
    exact(&raw, 512, &[5, 8, 3, 6, 7, 4, 9, 10, 0])
}

#[test]
fn split_descriptor_local_header_directory_records_and_end() -> io::Result<()> {
    // First descriptor starts at 507. Its directory entry gives the tuple.
    let raw = archive(&[(476, false, true), (1200, false, false)]);
    exact(&raw, 512, &[5, 2, 0, 4])?;

    // The second local header starts at 508.
    let raw = archive(&[
        (477, false, false),
        (865, false, false),
        (600, false, false),
    ]);
    exact(&raw, 512, &[5, 9, 2, 6, 1])?;

    // The directory covers more than two sectors and starts inside a data run.
    let raw = archive(&[(70, false, false); 24]);
    exact(&raw, 512, &[6, 1, 7, 0, 9, 3, 5])?;

    // The end record straddles the final join.
    let raw = archive(&[(1000, false, false), (882, false, false)]);
    exact(&raw, 512, &[4, 6, 1, 5, 8])
}

#[test]
fn empty_members_and_large_allocation_units() -> io::Result<()> {
    let raw = archive(&[
        (0, false, false),
        (7800, false, false),
        (7950, false, true),
        (0, false, true),
    ]);
    exact(&raw, 4096, &[8, 4, 6, 1])
}

#[test]
fn duplicate_payload_or_directory_addresses_are_ambiguous() -> io::Result<()> {
    let raw = archive(&[(850, false, false), (850, false, false)]);
    for i in [1, 3] {
        let (mut disk, _) = scatter(&raw, 512, &[2, 5, 0, 7]);
        let bytes = &raw[i * 512..raw.len().min((i + 1) * 512)];
        disk.extend([0x55; 512]);
        disk.extend(bytes);
        let (stats, files, _) = scan(&disk, 512, raw.len(), false)?;
        assert_eq!(stats.fragment_ambiguous, 1, "{i} {stats:?} {files:?}");
        assert!(files.is_empty());
    }
    Ok(())
}

#[test]
fn no_reuse_of_a_sector_already_consumed_by_another_member() -> io::Result<()> {
    let mut raw = archive(&[(993, false, false), (993, false, false)]);
    raw.copy_within(512..1024, 1536);
    let crc = crc32fast::hash(&raw[1055..2048]).to_le_bytes();
    raw[1038..1042].copy_from_slice(&crc);
    raw[2064..2068].copy_from_slice(&crc);
    let slots = &[3, 1, 5, 8, 7];
    // Two genuine copies can be exchanged and must be reported as ambiguous.
    let (mut disk, _) = scatter(&raw, 512, slots);
    assert_eq!(scan(&disk, 512, raw.len(), false)?.0.fragment_ambiguous, 1);
    disk[PREFIX + 8 * 512..].fill(0xa5);
    let (stats, files, _) = scan(&disk, 512, raw.len(), false)?;
    assert_eq!(stats.fragment_ambiguous, 0);
    assert!(files.is_empty());
    Ok(())
}

#[test]
fn corrupt_members_metadata_and_unsupported_methods_are_rejected() -> io::Result<()> {
    let raw = archive(&[(850, false, true), (850, false, false)]);
    let central = raw.len() - 22 - 94;
    let desc = 31 + 850;
    for offset in [
        18,
        649,
        desc,
        desc + 4,
        desc + 8,
        desc + 12,
        desc + 16 + 14,
        1200,
        central + 16,
        central + 42,
        central + 46,
        raw.len() - 12,
        raw.len() - 6,
    ] {
        let mut corrupt = raw.clone();
        corrupt[offset] ^= 1;
        let (disk, _) = scatter(&corrupt, 512, &[2, 5, 0, 7]);
        let (stats, files, _) = scan(&disk, 512, raw.len(), false)?;
        assert!(files.is_empty(), "{offset} {stats:?} {files:?}");
    }
    for (offset, value) in [(6, 9), (8, 12)] {
        let mut opaque = raw.clone();
        opaque[offset] = value;
        opaque[central + 47 + offset + 2] = value;
        let (disk, _) = scatter(&opaque, 512, &[2, 5, 0, 7]);
        assert!(scan(&disk, 512, raw.len(), false)?.1.is_empty());
    }
    Ok(())
}

#[test]
fn wide_deflate_jumps_and_a_name_starting_on_its_own_unit() -> io::Result<()> {
    // The compressed payload has three trailing units. The next mandatory
    // signature fixes the last of these, leaving two positions to search.
    let raw = archive(&[(1500, true, true), (660, false, true)]);
    exact(&raw, 512, &[50, 2, 55, 8, 39])?;

    // The second fixed header ends at 512. Its one-byte name moves with data.
    let raw = archive(&[
        (451, false, false),
        (909, false, false),
        (660, false, false),
    ]);
    exact(&raw, 512, &[50, 4, 9, 39, 41])
}

#[test]
fn distinct_indirect_blocks_in_two_members() -> io::Result<()> {
    let raw = archive(&[(6900, false, false), (6800, false, true)]);
    let mut disk = Vec::new();
    for (i, unit) in raw.chunks(512).enumerate() {
        if matches!(i, 12 | 21) {
            for x in 1..=128_u32 {
                disk.extend((x + i as u32).to_le_bytes());
            }
        }
        disk.extend(unit);
    }
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("indirect.img");
    let dst = tmp.path().join("recovered");
    fs::write(&src, disk)?;
    let opts = Options {
        mode_ext2: true,
        formats: vec!["zip".into()],
        ..Options::default()
    };
    let mut hits = Vec::new();
    let stats = run(&src, Some(&dst), &opts, &Cancel::default(), |event| {
        if let Event::Found(hit) = event {
            hits.push(hit);
        }
    })?;
    assert_eq!(stats.fragmented, 1, "{stats:?} {hits:?}");
    assert_eq!(hits[0].fragments.len(), 3);
    assert_eq!(fs::read(dst.join(hits[0].filename.as_ref().unwrap()))?, raw);
    assert!(verify(&dst)?.ok());
    Ok(())
}

#[test]
fn partial_end_fields_cannot_identify_a_sector() -> io::Result<()> {
    for tail in 1..=5 {
        let raw = archive(&[(900, false, false), (970 + tail, false, false)]);
        assert_eq!(raw.len(), 2048 + tail);
        let (mut disk, _) = scatter(&raw, 512, &[8, 3, 6, 0, 5]);
        // Even the physical successor reproduces the entire archive digest
        // at the wrong address. The tail lacks a full checked field.
        disk[PREFIX + 512..PREFIX + 512 + tail].copy_from_slice(&raw[2048..]);
        let (stats, files, _) = scan(&disk, 512, raw.len(), false)?;
        assert!(files.is_empty(), "{tail} {stats:?} {files:?}");
    }
    Ok(())
}

#[test]
fn split_local_lengths_can_look_valid_in_neighboring_slack() -> io::Result<()> {
    for size in [452, 453, 454] {
        // The first boundary cuts the second header after 29, 28 or 27
        // bytes. Slack supplies plausible name and extra lengths.
        let raw = archive(&[
            (size, false, false),
            (1100, false, true),
            (885, false, false),
        ]);
        let (mut disk, expected) = scatter(&raw, 512, &[12, 5, 43, 21, 29, 38]);
        disk[PREFIX + 13 * 512..PREFIX + 14 * 512].fill(0);
        exact_image(&raw, 512, &disk, expected)?;
        // Do not discard a genuine physical successor at this boundary.
        exact(&raw, 512, &[12, 13, 43, 21, 29, 38])?;

        // The same continuation at two possible addresses is ambiguous.
        disk.copy_within(PREFIX + 5 * 512..PREFIX + 6 * 512, PREFIX + 9 * 512);
        let (stats, files, _) = scan(&disk, 512, raw.len(), false)?;
        assert_eq!(stats.fragment_ambiguous, 1, "{stats:?} {files:?}");
        assert!(files.is_empty());
    }
    Ok(())
}

#[test]
fn split_directory_offset_cannot_mask_an_intact_size_hint() -> io::Result<()> {
    // A gap follows the first descriptor signature. A different central
    // entry starts 35 bytes before a gap, so its apparent local offset
    // comes from unrelated zeros. The intact entry still identifies A.
    let raw = archive(&[(477, false, true), (930, false, true)]);
    assert_eq!(&raw[508..512], b"PK\x07\x08");
    assert_eq!(&raw[1501..1505], b"PK\x01\x02");
    let (mut disk, expected) = scatter(&raw, 512, &[8, 1, 4, 7]);
    disk[PREFIX + 5 * 512..PREFIX + 6 * 512].fill(0);
    exact_image(&raw, 512, &disk, expected)?;

    // A locator hint cannot take the place of a valid mapped descriptor.
    disk[PREFIX + 512] ^= 1;
    assert!(scan(&disk, 512, raw.len(), false)?.1.is_empty());
    Ok(())
}

#[test]
fn deflate_prefix_and_descriptor_narrow_four_scattered_units() -> io::Result<()> {
    // Six compressed bytes precede the first split. Neither the dynamic
    // header nor the two intervening full sectors are physically adjacent.
    let raw = archive(&[(444, false, false), (1500, true, true), (500, false, false)]);
    let descriptor = raw.windows(4).position(|w| w == b"PK\x07\x08").unwrap();
    assert_eq!(descriptor / 512, 4);
    assert_eq!((raw[506] >> 1) & 3, 2);
    let slots = [20, 56, 2, 39, 9, 48];
    exact(&raw, 512, &slots)?;
    let (mut disk, _) = scatter(&raw, 512, &slots);
    disk[PREFIX + 2 * 512 + 211] ^= 1;
    assert!(scan(&disk, 512, raw.len(), false)?.1.is_empty());
    Ok(())
}

#[test]
fn simultaneous_splits_leave_only_the_central_tuple_intact() -> io::Result<()> {
    // The descriptor lacks the expanded size. The corresponding central
    // header ends at the physical image boundary before its local offset.
    let raw = archive(&[(469, false, true), (891, false, true)]);
    assert_eq!(&raw[500..504], b"PK\x07\x08");
    assert_eq!(&raw[1501..1505], b"PK\x01\x02");
    let slots = [4, 1, 8, 3];
    exact(&raw, 512, &slots)?;
    let (mut disk, _) = scatter(&raw, 512, &slots);
    // A wrong local offset in the recovered suffix must invalidate the join.
    disk[PREFIX + 3 * 512 + 7] ^= 1;
    assert!(scan(&disk, 512, raw.len(), false)?.1.is_empty());
    Ok(())
}

#[test]
fn compressed_member_ends_one_byte_before_a_signature_split() -> io::Result<()> {
    // Adjust the preceding member so the descriptor's P is the last
    // byte of the third unit, independent of the encoder's exact size.
    let entries = |n| [(n, false, false), (1090, true, true), (580, false, true)];
    let sample = archive(&entries(0));
    let position = sample.windows(4).position(|w| w == b"PK\x07\x08").unwrap();
    let raw = archive(&entries(1535 - position));
    assert_eq!(&raw[1535..1539], b"PK\x07\x08");
    let slots = [8, 53, 1, 22, 40];
    exact(&raw, 512, &slots)?;
    let (mut disk, _) = scatter(&raw, 512, &slots);
    disk[PREFIX + 22 * 512] ^= 1;
    assert!(scan(&disk, 512, raw.len(), false)?.1.is_empty());
    Ok(())
}
