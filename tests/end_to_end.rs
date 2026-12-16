//! The same deleted archive should be recoverable through either the filesystem
//! or the carver. No mounts, external filesystem tools, or privileges required.
use flate2::{Compression, write::GzEncoder};
use rescue::{Cancel, Event, Fragment, Integrity, Options, filesystem};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
};

const BASE: usize = 1 << 20;
const BLOCK: usize = 1024;
const VOLUME: usize = 128 * BLOCK;
const fn at(block: usize) -> usize {
    BASE + block * BLOCK
}

fn put32(dst: &mut [u8], pos: usize, value: u32) {
    dst[pos..pos + 4].copy_from_slice(&value.to_le_bytes());
}

fn gzip(bytes: &[u8]) -> io::Result<Vec<u8>> {
    let mut stream = GzEncoder::new(Vec::new(), Compression::none());
    stream.write_all(bytes)?;
    stream.finish()
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

// One ext2 revision 0 group without a partition table. Bitmap bits start at
// block 1. Blocks 1..=7 and 14..=15 are in use, all others in the group free.
fn image(archive: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0; at(160)];
    let sb = &mut bytes[at(1)..at(2)];
    for (pos, n) in [
        (0, 16),
        (4, 128),
        (12, 118),
        (16, 5),
        (20, 1),
        (32, 128),
        (36, 128),
        (40, 16),
    ] {
        put32(sb, pos, n);
    }
    sb[56..60].copy_from_slice(&[0x53, 0xef, 1, 0]);
    let group = &mut bytes[at(2)..at(3)];
    put32(group, 0, 3);
    put32(group, 4, 4);
    put32(group, 8, 5);
    group[12..18].copy_from_slice(&[118, 0, 5, 0, 1, 0]);
    bytes[at(3)..at(3) + 2].copy_from_slice(&[0x7f, 0x60]);
    bytes[at(3) + 15] = 0x80;
    bytes[at(3) + 16..at(5)].fill(0xff);
    bytes[at(4) + 1] = 0x07; // Inodes 1 through 11 are allocated.
    for (id, mode, size, links, first, second) in [
        (2, 0x41edu16, BLOCK, 2, 7, 0),
        (11, 0x81a4, 2 * BLOCK, 1, 14, 15),
        (12, 0x81a4, archive.len(), 0, 8, 10),
    ] {
        let inode = &mut bytes[at(5) + (id - 1) * 128..];
        inode[..2].copy_from_slice(&mode.to_le_bytes());
        put32(inode, 4, size as u32);
        if links == 0 {
            put32(inode, 20, 1_700_000_000);
        }
        inode[26] = links;
        put32(inode, 28, if second == 0 { 2 } else { 4 });
        put32(inode, 40, first);
        put32(inode, 44, second);
    }
    // Removing notes.gz extended the preceding directory record over it.
    for (pos, id, length, name) in [
        (0, 2, 12u16, &b"."[..]),
        (12, 2, 12, b".."),
        (24, 11, 1000, b"live.bin"),
        (40, 12, 984, b"notes.gz"),
    ] {
        let record = &mut bytes[at(7) + pos..];
        put32(record, 0, id);
        record[4..6].copy_from_slice(&length.to_le_bytes());
        record[6] = name.len() as u8;
        record[8..8 + name.len()].copy_from_slice(name);
    }
    bytes[at(8)..at(9)].copy_from_slice(&archive[..BLOCK]);
    bytes[at(9)..at(11)].fill(0xab); // Foreign block and final file slack.
    bytes[at(10)..at(10) + archive.len() - BLOCK].copy_from_slice(&archive[BLOCK..]);
    bytes
}

#[test]
fn unallocated_carving_matches_deleted_inode_and_stops_at_allocated_data() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("evidence");
    let saved = temp.path().join("carved");
    let by_id = temp.path().join("export");
    let archive = gzip(&[0x62; 1500])?;
    let other = gzip(b"another free file")?;
    let mut bytes = image(&archive);
    // Valid gzip data crossing into a live file, wholly in it, after it, and
    // past the filesystem. Only the one after it is eligible in free space.
    for (block, data) in [
        (13, gzip(&[0x61; 1300])?),
        (15, gzip(b"live file")?),
        (16, other.clone()),
        (128, gzip(b"outside the volume")?),
    ] {
        bytes[at(block)..at(block) + data.len()].copy_from_slice(&data);
    }
    fs::write(&path, &bytes)?;
    let cancel = Cancel::default();
    let opts = Options {
        offset: BASE as u64,
        formats: vec!["gz".into()],
        fragments: true,
        fragment_block_size: BLOCK as u64,
        threads: 2,
        chunk_size: 511,
        ..Options::default()
    };
    // Positive control. All decoys are valid without the allocation filter.
    let mut offsets = vec![];
    rescue::run(&path, None, &opts, &cancel, |event| {
        if let Event::Found(file) = event {
            offsets.push(file.offset);
        }
    })?;
    assert_eq!(offsets, [8, 13, 15, 16, 128].map(|block| at(block) as u64));

    let mut files = vec![];
    let opts = Options {
        unallocated: true,
        ..opts
    };
    let stats = rescue::run(&path, Some(&saved), &opts, &cancel, |event| {
        if let Event::Found(file) = event {
            files.push(file);
        }
    })?;
    assert_eq!(stats.scanned, (bytes.len() - BASE) as u64);
    assert_eq!(
        stats.skipped_allocated,
        (10 * BLOCK + bytes.len() - BASE - VOLUME) as u64
    );
    assert_eq!((stats.files, stats.fragmented), (2, 1));
    assert_eq!(files.len(), 2);
    assert_eq!(
        files[0].fragments,
        [
            Fragment {
                offset: at(8) as u64,
                size: BLOCK as u64
            },
            Fragment {
                offset: at(10) as u64,
                size: (archive.len() - BLOCK) as u64
            },
        ]
    );
    assert!(files[1].fragments.is_empty());
    for (file, block, expected) in [(&files[0], 8, &archive), (&files[1], 16, &other)] {
        assert_eq!(file.offset, at(block) as u64);
        assert_eq!(file.integrity, Integrity::Checksum);
        assert_eq!(file.sha256, Some(digest(expected)));
        assert_eq!(
            fs::read(saved.join(file.filename.as_ref().unwrap()))?,
            *expected
        );
    }
    assert!(rescue::verify(&saved)?.ok());
    assert_eq!(
        filesystem::recover(&path, BASE as u64, 12, &by_id, &cancel)?,
        digest(&archive)
    );
    assert_eq!(fs::read(by_id)?, archive);
    assert_eq!(fs::read(path)?, bytes);
    Ok(())
}

#[cfg(feature = "cli")]
#[test]
fn discover_rebuild_browse_and_export_deleted_archive() -> io::Result<()> {
    use rescue::disk;
    use serde_json::{Value, json};
    use std::process::Command;

    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let archive = gzip(&[0x55; 1749])?;
    let original = image(&archive);
    fs::write(dir.join("source.img"), &original)?;
    let cli = |args: &[&str], code: i32| {
        let out = Command::new(env!("CARGO_BIN_EXE_rescue"))
            .current_dir(dir)
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(code),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>()
    };
    let discovered = cli(&["inspect", "source.img", "--deep"], 0);
    let candidate = &discovered[0]["partitions"][0];
    assert_eq!(candidate["filesystem"], "ext2");
    assert_eq!(candidate["offset"], BASE);
    assert_eq!(candidate["size"], VOLUME);
    let rebuilt = cli(
        &[
            "rebuild",
            "source.img",
            "--scheme",
            "gpt",
            "--volumes",
            &candidate["offset"].to_string(),
            "-o",
            "copy.img",
        ],
        0,
    );
    assert_eq!(rebuilt[0]["volumes"], json!([BASE]));
    let copy = dir.join("copy.img");
    let cancel = Cancel::default();
    let layout = disk::inspect(&copy, 512, false, &cancel)?;
    assert_eq!(layout.scheme, "GPT");
    assert!(layout.warnings.is_empty());
    assert_eq!(layout.partitions.len(), 1);
    let volume = &layout.partitions[0];
    assert_eq!((volume.offset, volume.size), (BASE as u64, VOLUME as u64));
    let offset = volume.offset.to_string();
    let listed = cli(
        &[
            "fs-list",
            "copy.img",
            "--offset",
            &offset,
            "--deleted",
            "--recoverable",
        ],
        0,
    );
    assert_eq!(listed.len(), 1);
    let entry = &listed[0];
    assert_eq!(entry["filesystem"], "ext");
    assert_eq!(entry["path"], "/notes.gz");
    assert_eq!(entry["size"], archive.len());
    assert_eq!(entry["id"], 12);
    assert_eq!(entry["deleted"], true);
    assert_eq!(entry["recoverable"], true);

    // Exporting just the partition rebases the volume to byte zero. Its
    // directory metadata and inode IDs must survive that change of origin.
    let partition = dir.join("volume.img");
    let hash = disk::export(&copy, &partition, volume.offset, volume.size, &cancel)?;
    assert_eq!(hash, digest(&original[BASE..BASE + VOLUME]));
    assert_eq!(fs::read(&partition)?, original[BASE..BASE + VOLUME]);
    let mut rebased = vec![];
    filesystem::list(&partition, 0, &cancel, |record| {
        if record.deleted {
            rebased.push(json!(record));
        }
    })?;
    assert_eq!(rebased, listed);

    let id = entry["id"].to_string();
    let export = [
        "fs-recover",
        "copy.img",
        "--offset",
        &offset,
        "--id",
        &id,
        "-o",
        "chosen.gz",
    ];
    assert_eq!(cli(&export, 0)[0]["sha256"], digest(&archive));
    // A second attempt must preserve the caller's existing contents.
    let chosen = dir.join("chosen.gz");
    assert_eq!(fs::read(&chosen)?, archive);
    fs::write(&chosen, b"preserve this")?;
    cli(&export, 1);
    assert_eq!(fs::read(chosen)?, b"preserve this");
    assert!(!dir.join("notes.gz").exists());
    assert_eq!(
        fs::read(copy)?[BASE..BASE + VOLUME],
        original[BASE..BASE + VOLUME]
    );
    assert_eq!(fs::read(dir.join("source.img"))?, original);
    Ok(())
}
