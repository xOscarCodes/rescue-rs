//! Self-contained images, including independent allocation and B-tree records.
use rescue::{Cancel, hfs};
use sha2::{Digest, Sha256};
use std::{fs, io};

#[path = "common/hfs.rs"]
mod hfs_image;
use hfs_image::*;

fn reject(b: &[u8], base: u64, length: u64, cancel: &Cancel) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("image");
    let dest = dir.path().join("copy");
    fs::write(&src, b).unwrap();
    assert!(hfs::repair_header(&src, &dest, base, length, cancel).is_err());
    assert_eq!(fs::read(src).unwrap(), b);
    assert!(!dest.exists());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn copies_both_directions_and_hashes_the_whole_new_image() -> io::Result<()> {
    for signature in [b"BD".as_slice(), b"H+\0\x04", b"HX\0\x05"] {
        let expected = fixture(signature);
        for (at, fill) in [(PRIMARY, 0), (BACKUP, 0xff), (PRIMARY, 1)] {
            let mut image = expected.clone();
            if fill == 1 {
                image[at] ^= 1; // Corrupted signature with matching identity and geometry.
            } else {
                image[at..at + 512].fill(fill);
            }
            let dir = tempfile::tempdir()?;
            let src = dir.path().join("source.dd");
            let dest = dir.path().join("new.img");
            fs::write(&src, &image)?;
            let cancel = Cancel::default();
            let hash = hfs::repair_header(&src, &dest, BASE as u64, LEN as u64, &cancel)?;
            assert_eq!(hash, format!("{:x}", Sha256::digest(&expected)));
            assert_eq!(fs::read(&src)?, image);
            assert_eq!(fs::read(&dest)?, expected);
            let result = hfs::repair_header(&src, &dest, BASE as u64, LEN as u64, &cancel);
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(fs::read(&dest)?, expected);
            if signature != b"BD" {
                let mut free = 0;
                hfs::free_ranges(&dest, BASE as u64, &cancel, |_, n| {
                    free += n;
                    Ok(())
                })?;
                assert_eq!(free, 58 * 4096);
            }
        }
    }
    Ok(())
}

#[test]
fn ambiguous_damaged_or_mismatched_headers_publish_nothing() {
    let check = |b: &[u8]| reject(b, BASE as u64, LEN as u64, &Cancel::default());
    for sig in [b"BD".as_slice(), b"H+\0\x04", b"HX\0\x05"] {
        let mut b = fixture(sig);
        check(&b);
        b[PRIMARY + 8] ^= 1;
        check(&b); // two plausible but different copies
        b[PRIMARY + 8] ^= 1;
        b[PRIMARY] ^= 1;
        let creation = if sig == b"BD" { 2 } else { 16 };
        b[PRIMARY + creation] ^= 1;
        check(&b);
        b[PRIMARY..PRIMARY + 512].fill(0x23);
        check(&b);
        b[PRIMARY..PRIMARY + 512].fill(0);
        b[BACKUP..BACKUP + 512].fill(0);
        check(&b);
    }
}

#[test]
fn independent_geometry_allocation_and_tree_checks() {
    for sig in [b"BD".as_slice(), b"H+\0\x04"] {
        let mut b = fixture(sig);
        b[BACKUP..BACKUP + 512].fill(0);
        let damage = if sig == b"BD" {
            vec![
                1024 + 14,
                1024 + 19,
                1024 + 20,
                1024 + 34,
                1024 + 36,
                1024 + 150,
                3 * 512,
                4 * 512 + 8,
                5 * 512 + 8,
            ]
        } else {
            vec![
                1024 + 3,
                1024 + 40,
                1024 + 47,
                1024 + 48,
                1024 + 128,
                4096,
                2 * 4096 + 8,
                3 * 4096 + 8,
            ]
        };
        for position in damage {
            let mut bad = b.clone();
            bad[BASE + position] ^= 0xff;
            reject(&bad, BASE as u64, LEN as u64, &Cancel::default());
        }
    }
}

#[test]
fn bounds_alignment_and_cancellation_are_checked_before_publication() {
    let mut b = fixture(b"H+\0\x04");
    b[BACKUP..BACKUP + 512].fill(0);
    let base = BASE as u64;
    let length = LEN as u64;
    let cancel = Cancel::default();
    for (start, bytes) in [
        (base, length + 512),
        (base, length - 512),
        (base, length - 1),
        (base + 1, length),
        (base, 2048),
        (base, 0),
        (base, u64::MAX - 511),
        (u64::MAX - 511, length),
    ] {
        reject(&b, start, bytes, &cancel);
    }
    cancel.cancel();
    reject(&b, base, length, &cancel);
}

#[test]
fn compressed_evidence_becomes_a_standalone_raw_image() -> io::Result<()> {
    use ewf_image::{EwfWriter, WriteCompression, WriteFormat, WriteOptions};

    let dir = tempfile::tempdir()?;
    let image = dir.path().join("volume.E01");
    let copy = dir.path().join("raw.img");
    let expected = fixture(b"H+\0\x04")[BASE..BASE + LEN].to_vec();
    let mut raw = expected.clone();
    raw[1024..1536].fill(0);
    let mut writer = EwfWriter::create(
        &image,
        WriteOptions {
            format: WriteFormat::Ewf1Physical,
            compression: WriteCompression::Zlib,
            ..WriteOptions::default()
        },
    )
    .map_err(io::Error::other)?;
    writer.write_all(&raw).map_err(io::Error::other)?;
    writer.finish().map_err(io::Error::other)?;
    let original = fs::read(&image)?;
    let hash = hfs::repair_header(&image, &copy, 0, LEN as u64, &Cancel::default())?;
    assert_eq!(hash, format!("{:x}", Sha256::digest(&expected)));
    assert_eq!(fs::read(&copy)?, expected);
    assert_eq!(fs::read(&image)?, original);
    Ok(())
}

#[test]
fn rejects_wrappers_overlapping_trees_and_conflicting_volume_ids() {
    let check = |b: &[u8]| reject(b, BASE as u64, LEN as u64, &Cancel::default());
    let mut b = fixture(b"BD");
    b[BACKUP..BACKUP + 512].fill(0);
    b[PRIMARY + 124..PRIMARY + 126].copy_from_slice(b"H+");
    check(&b);
    b[PRIMARY + 124..PRIMARY + 126].fill(0);
    p16(&mut b, PRIMARY + 150, 0);
    check(&b);
    let mut b = fixture(b"H+\0\x04");
    b[PRIMARY] ^= 1;
    b[PRIMARY + 104] ^= 1;
    check(&b);
    b[PRIMARY + 104] ^= 1;
    b[PRIMARY..PRIMARY + 2].copy_from_slice(b"HX");
    check(&b);
}

#[test]
fn journal_info_block_must_be_allocated_and_disjoint() -> io::Result<()> {
    let mut b = fixture(b"HX\0\x05");
    b[BACKUP..BACKUP + 512].fill(0);
    p32(&mut b, PRIMARY + 4, 1 << 13);
    for block in [0, 1, 2, 3, 5, 63, 64, u32::MAX] {
        p32(&mut b, PRIMARY + 12, block);
        reject(&b, BASE as u64, LEN as u64, &Cancel::default());
    }
    // Allocate a separate block, preserving its bytes without journal replay.
    p32(&mut b, PRIMARY + 12, 5);
    p32(&mut b, PRIMARY + 48, 57);
    b[BASE + 4096] |= 0x04;
    b[BASE + 5 * 4096..BASE + 6 * 4096].fill(0x91);
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("source.img");
    let dest = dir.path().join("copy.img");
    fs::write(&src, &b)?;
    hfs::repair_header(&src, &dest, BASE as u64, LEN as u64, &Cancel::default())?;
    b.copy_within(PRIMARY..PRIMARY + 512, BACKUP);
    assert_eq!(fs::read(dest)?, b);
    Ok(())
}

fn deep(bytes: &[u8], sector: u32) -> io::Result<Vec<rescue::disk::Partition>> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("disk");
    fs::write(&path, bytes)?;
    let result = rescue::disk::inspect(&path, sector, true, &Cancel::default())?;
    assert!(fs::read(&path)? == bytes);
    Ok(result.partitions)
}

#[test]
fn deep_infers_hfs_locations_from_alternates_and_separate_trees() -> io::Result<()> {
    let base = LEN + 4096;
    let end = base + LEN;
    let at = end - 1024;
    for (fs, signature, bitmap, catalog) in [
        ("HFS", b"BD".as_slice(), 1536, 5 * 512),
        ("HFS+", b"H+\0\x04", 4096, 3 * 4096),
        ("HFSX", b"HX\0\x05", 4096, 3 * 4096),
    ] {
        let mut bytes = vec![0; end + LEN];
        bytes[base..end].copy_from_slice(&fixture(signature)[BASE..BASE + LEN]);
        for sector in [512, 4096] {
            let healthy = deep(&bytes, sector)?;
            assert_eq!(healthy.len(), 1, "{healthy:?}");
            assert_eq!(healthy[0].offset, base as u64);
            assert_eq!(healthy[0].source, "volume scan");
        }
        bytes[base + 1024..base + 1536].fill(0);
        for sector in [512, 4096] {
            for n in [end, bytes.len()] {
                let found = deep(&bytes[..n], sector)?;
                assert_eq!(found.len(), 1, "{fs} {sector} {found:?}");
                assert_eq!(found[0].offset, base as u64);
                assert_eq!(found[0].size, LEN as u64);
                assert_eq!(found[0].filesystem.as_deref(), Some(fs));
                assert_eq!(
                    found[0].source,
                    format!("{fs} alternate header at byte {at}")
                );
                if fs == "HFS" {
                    assert_eq!(found[0].name, "Mac");
                }
            }
            assert!(deep(&bytes[..end - 1], sector)?.is_empty());
        }
        for pos in [base + bitmap, base + catalog + 8, base + 1024] {
            bytes[pos] ^= 0xff;
            assert!(deep(&bytes, 512)?.is_empty());
            bytes[pos] ^= 0xff;
        }
        // The same header could also be a primary for a different range.
        // Independent metadata at both locations makes the start ambiguous.
        bytes.copy_within(base + 1536..base + LEN - 1024, at - 1024 + 1536);
        assert!(deep(&bytes, 512)?.is_empty());
    }
    Ok(())
}

#[test]
fn deep_limits_independent_hfs_reads() {
    let mut bytes = vec![0; 512];
    bytes[..4].copy_from_slice(b"H+\0\x04");
    p32(&mut bytes, 40, 512);
    p32(&mut bytes, 44, 8);
    let result = deep(&bytes.repeat(256), 512);
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("too many HFS header probes")
    );
}
