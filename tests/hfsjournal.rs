//! Standalone JNLx fixtures. The allocation size, sector size, block-list
//! size, image prefix and volume tail deliberately differ.
use ewf_image::{EwfWriter, WriteCompression, WriteFormat, WriteOptions};
use rescue::{Cancel, hfs::replay_journal};
use std::{fs, io};

const BASE: usize = 1536;
const VOLUME: usize = 512 * 1024;
const VH: usize = BASE + 1024;
const JIB: usize = BASE + 4096;
const LOG: usize = BASE + 8192;
const SIZE: usize = 256 * 1024;
const TARGET: usize = 384 * 1024;
const SECTOR: u64 = (TARGET / 512) as u64;
const LIST: usize = LOG + 512;

fn checksum(bytes: &[u8]) -> u32 {
    let mut n: u32 = 0;
    for &byte in bytes {
        n = (n << 8) ^ n.wrapping_add(byte as u32);
    }
    !n
}

#[derive(Clone, Copy)]
enum Order {
    Big,
    Little,
}

impl Order {
    fn put<const N: usize>(self, b: &mut [u8], pos: usize, mut bytes: [u8; N]) {
        if matches!(self, Self::Little) {
            bytes.reverse();
        }
        b[pos..pos + N].copy_from_slice(&bytes);
    }

    fn seal(self, raw: &mut [u8], at: usize) {
        raw[at..at + 4].fill(0);
        self.put(raw, at, checksum(raw).to_be_bytes());
    }
}

use Order::{Big, Little};

struct List<'a> {
    flags: u32,
    sequence: u32,
    more: bool,
    entries: &'a [(u64, usize, u8)],
}

fn fixture(order: Order, sector: usize, start: usize, lists: &[List<'_>]) -> Vec<u8> {
    let mut disk = vec![0; BASE + VOLUME + 2048];
    disk[..BASE].fill(0xee);
    disk[BASE + VOLUME..].fill(0xff);
    disk[VH..VH + 4].copy_from_slice(b"H+\0\x04");
    Big.put(&mut disk, VH + 4, 0x2000u32.to_be_bytes());
    Big.put(&mut disk, VH + 12, 1u32.to_be_bytes());
    Big.put(&mut disk, VH + 40, 4096u32.to_be_bytes());
    Big.put(&mut disk, VH + 44, ((VOLUME / 4096) as u32).to_be_bytes());
    Big.put(&mut disk, JIB, 1u32.to_be_bytes());
    Big.put(&mut disk, JIB + 36, 8192u64.to_be_bytes());
    Big.put(&mut disk, JIB + 44, (SIZE as u64).to_be_bytes());

    let list_size = sector.max(1024);
    let mut log = vec![];
    for list in lists {
        let mut chunk = vec![0; list_size];
        order.put(&mut chunk, 0, ((list_size / 16 - 1) as u16).to_be_bytes());
        order.put(
            &mut chunk,
            2,
            ((list.entries.len() + 1) as u16).to_be_bytes(),
        );
        order.put(&mut chunk, 12, list.flags.to_be_bytes());
        if list.more {
            order.put(&mut chunk, 16, 0xabcd1234u64.to_be_bytes());
        }
        order.put(&mut chunk, 28, list.sequence.to_be_bytes());
        for (i, &(block, len, value)) in list.entries.iter().enumerate() {
            let pos = 32 + i * 16;
            let payload = vec![value; len];
            order.put(&mut chunk, pos, block.to_be_bytes());
            order.put(&mut chunk, pos + 8, (len as u32).to_be_bytes());
            if block != u64::MAX && list.flags & 1 != 0 {
                order.put(&mut chunk, pos + 12, checksum(&payload).to_be_bytes());
            }
            chunk.extend(payload);
        }
        let used = chunk.len() as u32;
        order.put(&mut chunk, 4, used.to_be_bytes());
        order.seal(&mut chunk[..32], 8);
        log.extend(chunk);
    }
    assert!(log.len() < SIZE - sector);
    let header = &mut disk[LOG..LOG + sector];
    order.put(header, 0, *b"JNLx");
    order.put(header, 4, 0x12345678u32.to_be_bytes());
    order.put(header, 8, (start as u64).to_be_bytes());
    let end = sector + (start - sector + log.len()) % (SIZE - sector);
    order.put(header, 16, (end as u64).to_be_bytes());
    order.put(header, 24, (SIZE as u64).to_be_bytes());
    order.put(header, 32, (list_size as u32).to_be_bytes());
    order.put(header, 40, (sector as u32).to_be_bytes());
    order.put(
        header,
        44,
        lists.last().map_or(0, |x| x.sequence).to_be_bytes(),
    );
    order.seal(&mut header[..44], 36);
    disk[LOG + sector..LOG + SIZE].fill(0x5a); // stale bytes outside the active log
    for (i, byte) in log.into_iter().enumerate() {
        disk[LOG + sector + (start - sector + i) % (SIZE - sector)] = byte;
    }
    disk
}

fn simple(order: Order) -> Vec<u8> {
    fixture(
        order,
        512,
        512,
        &[List {
            flags: 3,
            sequence: 19,
            more: false,
            entries: &[(SECTOR, 512, 0xa3)],
        }],
    )
}

#[test]
fn checksums_and_full_copy_are_stable_in_both_byte_orders() -> io::Result<()> {
    for (order, old, list, new) in [
        (Little, 0x08bcaf7bu32, 0xdadca4a2u32, 0x08b2af75u32),
        (Big, 0x879d5f7b, 0xffc0f9a2, 0x879d5175),
    ] {
        let dir = tempfile::tempdir()?;
        let src = dir.path().join("input.img");
        let dst = dir.path().join("output.img");
        let again = dir.path().join("again.img");
        let cancel = Cancel::default();
        let image = simple(order);
        let mut expected = image.clone();
        order.put(&mut expected, LOG + 36, old.to_be_bytes());
        order.put(&mut expected, LIST + 8, list.to_be_bytes());
        order.put(&mut expected, LIST + 44, 0x69d135ffu32.to_be_bytes());
        assert!(image == expected);
        fs::write(&src, &image)?;
        let report = replay_journal(&src, &dst, BASE as u64, &cancel)?;
        assert_eq!(
            (report.transactions, report.blocks, report.bytes),
            (1, 1, 512)
        );
        assert_eq!(report.unchecked_blocks, 0);
        order.put(&mut expected, LOG + 8, 2048u64.to_be_bytes());
        order.put(&mut expected, LOG + 36, new.to_be_bytes());
        expected[BASE + TARGET..BASE + TARGET + 512].fill(0xa3);
        assert!(fs::read(&src)? == image);
        assert!(fs::read(&dst)? == expected);
        let clean = replay_journal(&dst, &again, BASE as u64, &cancel)?;
        assert_eq!((clean.transactions, clean.blocks), (0, 0));
        assert!(fs::read(&again)? == expected);
    }
    Ok(())
}

#[test]
fn wrapped_hfsx_transactions_follow_list_order_and_skip_killed_blocks() -> io::Result<()> {
    for start in [SIZE, SIZE - 512, SIZE - 2048] {
        let dir = tempfile::tempdir()?;
        let src = dir.path().join("input.img");
        let dst = dir.path().join("output.img");
        let mut image = fixture(
            Little,
            512,
            start,
            &[
                List {
                    flags: 3,
                    sequence: 8,
                    more: true,
                    entries: &[(SECTOR, 69632, 0x11)],
                },
                List {
                    flags: 1,
                    sequence: 8,
                    more: false,
                    entries: &[(u64::MAX, 512, 0xdd), (SECTOR + 1, 1024, 0x22)],
                },
                List {
                    flags: 3,
                    sequence: 9,
                    more: false,
                    entries: &[(SECTOR + 2, 512, 0x33)],
                },
            ],
        );
        image[VH..VH + 4].copy_from_slice(b"HX\0\x05");
        fs::write(&src, &image)?;
        let report = replay_journal(&src, &dst, BASE as u64, &Cancel::default())?;
        assert_eq!(
            (report.transactions, report.blocks, report.skipped_blocks),
            (2, 3, 1)
        );
        let out = fs::read(&dst)?;
        let data = &out[BASE + TARGET..];
        assert_eq!(&data[..512], &[0x11; 512]);
        assert_eq!(&data[512..1024], &[0x22; 512]);
        assert_eq!(&data[1024..1536], &[0x33; 512]);
        assert!(data[1536..69632].iter().all(|&b| b == 0x11));
    }
    Ok(())
}

#[test]
fn legacy_chain_uses_device_sector_size_and_exports_raw_from_evidence() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("evidence.E01");
    let dst = dir.path().join("output.img");
    let disk = fixture(
        Big,
        4096,
        4096,
        &[
            List {
                flags: 0,
                sequence: 0xa3,
                more: false,
                entries: &[(96, 4096, 0x52)],
            },
            List {
                flags: 0,
                sequence: 0,
                more: false,
                entries: &[(97, 4096, 0x36)],
            },
        ],
    );
    let mut writer = EwfWriter::create(
        &src,
        WriteOptions {
            format: WriteFormat::Ewf1Physical,
            compression: WriteCompression::Zlib,
            ..WriteOptions::default()
        },
    )
    .map_err(io::Error::other)?;
    writer.write_all(&disk).map_err(io::Error::other)?;
    writer.finish().map_err(io::Error::other)?;
    let evidence = fs::read(&src)?;
    let report = replay_journal(&src, &dst, BASE as u64, &Cancel::default())?;
    assert_eq!(
        (report.transactions, report.blocks, report.unchecked_blocks),
        (1, 2, 2)
    );
    let raw = fs::read(&dst)?;
    assert_eq!(raw.len(), disk.len());
    assert_eq!(&raw[BASE + TARGET..][..4096], &[0x52; 4096]);
    assert_eq!(&raw[BASE + TARGET + 4096..][..4096], &[0x36; 4096]);
    assert!(fs::read(&src)? == evidence);
    Ok(())
}

fn reject(image: &[u8]) -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("source.img");
    let dst = dir.path().join("dest.img");
    fs::write(&src, image)?;
    replay_journal(&src, &dst, BASE as u64, &Cancel::default()).unwrap_err();
    assert!(!dst.exists());
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    assert!(fs::read(&src)? == image);
    Ok(())
}

#[test]
fn reject_bad_journal_geometry_and_torn_or_oversized_records() -> io::Result<()> {
    let original = simple(Big);
    reject(&original[..BASE + VOLUME - 1])?;
    for i in [VH, LOG, LOG + 36, LIST + 8, LIST + 44, LIST + 1024] {
        let mut disk = original.clone();
        disk[i] ^= 1;
        reject(&disk)?;
    }
    for (at, value) in [
        (VH + 4, 0),
        (VH + 12, 0),
        (VH + 12, u32::MAX),
        (VH + 40, 1023),
        (JIB, 2),
        (JIB, 5),
        (LOG + 4, 0),
        (LOG + 40, 0),
        (LOG + 32, 15),
        (LOG + 32, u32::MAX),
        (LIST, 0x003f_0040),
        (LIST, 0xffff_0002),
        (LIST + 4, 0),
        (LIST + 4, 1024),
        (LIST + 12, 1),
        (LIST + 12, 4),
        (LIST + 40, 0),
        (LIST + 40, 511),
        (LIST + 40, 4096),
        (LIST + 44, 0),
    ] {
        let mut disk = original.clone();
        Big.put(&mut disk, at, value.to_be_bytes());
        Big.seal(&mut disk[LOG..LOG + 44], 36);
        Big.seal(&mut disk[LIST..LIST + 32], 8);
        reject(&disk)?;
    }
    for (at, value) in [
        (JIB + 36, 4096),
        (JIB + 36, u64::MAX),
        (JIB + 44, u64::MAX),
        (LOG + 8, 0),
        (LOG + 8, 513),
        (LOG + 16, 1536),
        (LOG + 16, 2560),
        (LOG + 16, u64::MAX),
        (LOG + 24, 4096),
        (LIST + 16, 1),
        (LIST + 32, 8),
        (LIST + 32, 16),
        (LIST + 32, 1024),
        (LIST + 32, u64::MAX - 1),
        (LIST + 32, 2),
    ] {
        let mut disk = original.clone();
        Big.put(&mut disk, at, value.to_be_bytes());
        Big.seal(&mut disk[LOG..LOG + 44], 36);
        Big.seal(&mut disk[LIST..LIST + 32], 8);
        reject(&disk)?;
    }
    Ok(())
}

#[test]
fn invalid_second_list_never_publishes_an_earlier_transaction() -> io::Result<()> {
    let entries = &[(SECTOR, 512usize, 5u8)];
    for (flags, sequence) in [(3, 5), (1, 7), (3, 6)] {
        let mut disk = fixture(
            Little,
            512,
            512,
            &[
                List {
                    flags: 3,
                    sequence: 5,
                    more: false,
                    entries,
                },
                List {
                    flags,
                    sequence,
                    more: false,
                    entries,
                },
            ],
        );
        if sequence == 6 {
            disk[LIST + 1536 + 1024] ^= 1;
        }
        reject(&disk)?;
    }
    let legacy = fixture(
        Big,
        512,
        512,
        &[List {
            flags: 0,
            sequence: 1,
            more: false,
            entries,
        }],
    );
    reject(&legacy)
}

#[test]
fn cancelled_outside_or_occupied_destinations_preserve_all_files() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("source.img");
    let dst = dir.path().join("output.img");
    let image = simple(Little);
    fs::write(&src, &image)?;
    let cancel = Cancel::default();
    let base = BASE as u64;
    replay_journal(&src, &dst, u64::MAX, &cancel).unwrap_err();
    let stopped = Cancel::default();
    stopped.cancel();
    replay_journal(&src, &dst, base, &stopped).unwrap_err();
    assert!(!dst.exists());
    fs::write(&dst, b"preserve")?;
    for path in [&src, &dst] {
        let error = replay_journal(&src, path, base, &cancel).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    }
    assert!(fs::read(&src)? == image);
    assert_eq!(fs::read(&dst)?, b"preserve");
    assert_eq!(fs::read_dir(dir.path())?.count(), 2);
    Ok(())
}

#[test]
fn block_zero_can_update_the_volume_header_but_cannot_relocate_the_journal() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("source.img");
    let dst = dir.path().join("dest.img");
    let mut disk = fixture(
        Little,
        4096,
        SIZE - 8192,
        &[List {
            flags: 3,
            sequence: 19,
            more: false,
            entries: &[(0, 4096, 0)],
        }],
    );
    // The end cursor can be the exact journal size. This equals sector one.
    Little.put(&mut disk, LOG + 16, (SIZE as u64).to_be_bytes());
    Little.seal(&mut disk[LOG..LOG + 44], 36);
    let payload = LOG + SIZE - 4096;
    disk.copy_within(BASE..BASE + 4096, payload);
    Big.put(&mut disk, payload + 1024 + 48, 42u32.to_be_bytes());
    let seal_payload = |image: &mut [u8]| {
        let checksum = checksum(&image[payload..payload + 4096]);
        Little.put(image, payload - 4096 + 44, checksum.to_be_bytes());
    };
    seal_payload(&mut disk);
    fs::write(&src, &disk)?;
    let report = replay_journal(&src, &dst, BASE as u64, &Cancel::default())?;
    assert_eq!(report.blocks, 1);
    assert_eq!(&fs::read(dst)?[VH + 48..VH + 52], &42u32.to_be_bytes());
    Big.put(&mut disk, payload + 1024 + 12, 2u32.to_be_bytes());
    seal_payload(&mut disk);
    reject(&disk)
}

#[test]
fn hfs_partition_replay_cannot_extend_into_the_next_volume() -> io::Result<()> {
    use rescue::{disk::inspect_scoped, filesystem::replay_selected};
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("disk");
    let dest = dir.path().join("copy");
    let cancel = Cancel::default();
    let mut disk = simple(Big);
    disk[..512].fill(0);
    disk[450] = 0xaf;
    disk[510..512].copy_from_slice(&[0x55, 0xaa]);
    disk[454..458].copy_from_slice(&((BASE / 512) as u32).to_le_bytes());
    for size in [VOLUME - 512, VOLUME] {
        disk[458..462].copy_from_slice(&((size / 512) as u32).to_le_bytes());
        fs::write(&src, &disk)?;
        let (_, scopes) = inspect_scoped(&src, 512, false, &cancel)?;
        assert_eq!(scopes.len(), 1);
        for length in [0, 1024, (VOLUME - 1) as u64, u64::MAX] {
            assert!(
                rescue::filesystem::replay_range(
                    &src,
                    None,
                    &dest,
                    BASE as u64,
                    Some(length),
                    &cancel
                )
                .is_err()
            );
            assert!(!dest.exists());
        }
        let result = replay_selected(&src, None, &dest, &scopes[0], &cancel);
        if size < VOLUME {
            assert!(result.is_err());
            assert!(!dest.exists());
        } else {
            result?;
            let saved = fs::read(&dest)?;
            assert_eq!(&saved[..BASE], &disk[..BASE]);
            assert_eq!(&saved[BASE + VOLUME..], &disk[BASE + VOLUME..]);
            assert_eq!(saved[BASE + TARGET], 0xa3);
        }
        assert_eq!(fs::read(&src)?, disk);
    }
    Ok(())
}
