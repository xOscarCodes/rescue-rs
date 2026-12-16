//! The sample JPEG's last Huffman table spans the first sector boundary.
//! The next two boundaries lie inside its entropy-coded scan.
use rescue::{Cancel, Event, Finding, Fragment, Options, Stats, run, verify};
use std::{
    fs,
    io::{self, Read},
};

const SECTOR: usize = 512;
const LEAD: usize = 123;

fn sample() -> io::Result<Vec<u8>> {
    let mut original = Vec::new();
    flate2::read::GzDecoder::new(&include_bytes!("../examples/sample/image.dd.gz")[..])
        .read_to_end(&mut original)?;
    Ok(original[4 << 20..(4 << 20) + 1911].to_vec())
}

fn place(original: &[u8], layout: [usize; 4]) -> Vec<u8> {
    let mut disk = vec![0; LEAD + 64 * SECTOR];
    for (sector, bytes) in layout.into_iter().zip(original.chunks(SECTOR)) {
        let start = LEAD + sector * SECTOR;
        disk[start..start + bytes.len()].copy_from_slice(bytes);
    }
    disk
}

fn recover(disk: &[u8], max: u64) -> io::Result<(Stats, Vec<Finding>, Vec<u8>)> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("image.dd");
    let out = dir.path().join("out");
    fs::write(&path, disk)?;
    let opts = Options {
        offset: 17,
        fragments: true,
        max_file_size: max,
        formats: vec!["jpg".into()],
        threads: 1,
        ..Options::default()
    };
    let mut hits = Vec::new();
    let stats = run(&path, Some(&out), &opts, &Cancel::default(), |e| {
        if let Event::Found(f) = e {
            hits.push(f);
        }
    })?;
    assert!(verify(&out)?.ok());
    let bytes = match hits.first() {
        Some(f) => fs::read(out.join(f.filename.as_ref().unwrap()))?,
        None => Vec::new(),
    };
    Ok((stats, hits, bytes))
}

#[test]
fn jpeg_repairs_split_huffman_table_and_shuffled_scan() -> io::Result<()> {
    let original = sample()?;
    // Zero-filled unrelated sectors can decode for many MCUs. This
    // frontier exceeds the pending path bound at the penultimate jump.
    for layout in [
        [8, 15, 23, 49],
        [49, 23, 15, 8],
        [63, 0, 42, 7],
        [11, 10, 9, 8],
    ] {
        let disk = place(&original, layout);
        let (stats, hits, bytes) = recover(&disk, disk.len() as u64)?;
        assert_eq!((stats.fragment_limited, stats.fragment_ambiguous), (0, 0));
        assert_eq!(hits.len(), 1, "{layout:?}: {stats:?}");
        assert_eq!(bytes, original);
        let expected: Vec<_> = layout
            .into_iter()
            .zip(original.chunks(SECTOR))
            .map(|(index, bytes)| Fragment {
                offset: (LEAD + index * SECTOR) as u64,
                size: bytes.len() as u64,
            })
            .collect();
        assert_eq!(hits[0].fragments, expected);
    }
    Ok(())
}

#[test]
fn jpeg_cache_distinguishes_competing_source_addresses() -> io::Result<()> {
    let original = sample()?;
    let layout = [49, 23, 15, 8];
    for sector in &layout[1..] {
        let mut disk = place(&original, layout);
        let src = LEAD + sector * SECTOR;
        disk.copy_within(src..src + SECTOR, LEAD + 33 * SECTOR);
        let (stats, hits, _) = recover(&disk, disk.len() as u64)?;
        assert_eq!((stats.fragment_limited, stats.fragment_ambiguous), (0, 1));
        assert!(hits.is_empty());
    }
    Ok(())
}

#[test]
fn jpeg_chains_require_the_final_marker_within_the_file_limit() -> io::Result<()> {
    let original = sample()?;
    let disk = place(&original, [8, 15, 23, 49]);
    let max = original.len() as u64;
    assert!(recover(&disk, max - 1)?.1.is_empty());
    assert_eq!(recover(&disk, max)?.2, original);
    let disk = place(&original[..original.len() - 2], [8, 15, 23, 49]);
    assert!(recover(&disk, max)?.1.is_empty());
    Ok(())
}

#[test]
fn contiguous_abbreviated_jpeg_still_gets_the_ordinary_marker_check() -> io::Result<()> {
    // An abbreviated stream can rely on Huffman tables supplied separately.
    // The structural probe handles it, even though the splice decoder can't.
    let mut bytes = sample()?;
    let first = bytes.windows(2).position(|m| m == [0xff, 0xc4]).unwrap();
    let scan = bytes.windows(2).position(|m| m == [0xff, 0xda]).unwrap();
    bytes.drain(first..scan);
    let mut disk = vec![0; LEAD];
    disk.extend(&bytes);
    let (stats, hits, restored) = recover(&disk, disk.len() as u64)?;
    assert_eq!(stats.files, 1);
    assert!(hits[0].fragments.is_empty());
    assert_eq!(restored, bytes);
    Ok(())
}
