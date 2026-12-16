//! Synthetic progressive Huffman fixtures. See docs/progressive-jpeg.md
//! for the independent encoder recipe and PhotoRec comparison.
use rescue::{
    Cancel, Event, Finding, Fragment, Integrity, Options, Stats,
    assembly::{Checks, assemble},
    run, verify,
};
use std::{fs, io};

const SECTOR: usize = 512;
const LEAD: usize = 77;
const HASH: &str = "dff5e0561b90a2021e5a9a813cf6f5dceda92a0a474c1bcf1c5b78fc8a132c48";

fn place(original: &[u8], layout: [usize; 4]) -> Vec<u8> {
    let mut image = vec![0; LEAD + 64 * SECTOR];
    for (sector, bytes) in layout.into_iter().zip(original.chunks(SECTOR)) {
        let start = LEAD + sector * SECTOR;
        image[start..start + bytes.len()].copy_from_slice(bytes);
    }
    image
}

fn recover(image: &[u8], max: u64) -> io::Result<(Stats, Vec<Finding>, Vec<u8>)> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("disk.img");
    let dst = dir.path().join("recovery");
    fs::write(&path, image)?;
    let options = Options {
        fragments: true,
        formats: vec!["jpg".into()],
        max_file_size: max,
        threads: 1,
        ..Options::default()
    };
    let mut hits = Vec::new();
    let stats = run(&path, Some(&dst), &options, &Cancel::default(), |e| {
        if let Event::Found(found) = e {
            hits.push(found);
        }
    })?;
    assert!(verify(&dst)?.ok());
    let bytes = match hits.first() {
        Some(f) => fs::read(dst.join(f.filename.as_ref().unwrap()))?,
        None => Vec::new(),
    };
    Ok((stats, hits, bytes))
}

#[test]
fn progressive_reorders_runs_and_checks_exact_end() -> io::Result<()> {
    let original = color();
    let max = original.len() as u64;
    for layout in [
        [8, 9, 10, 11],
        [8, 10, 11, 12],
        [8, 9, 11, 12],
        [8, 9, 10, 12],
        [8, 9, 5, 6],
        [49, 8, 23, 15],
        [63, 0, 42, 7],
    ] {
        let image = place(&original, layout);
        let (stats, hits, bytes) = recover(&image, max)?;
        assert_eq!((stats.fragment_limited, stats.fragment_ambiguous), (0, 0));
        assert_eq!(hits.len(), 1, "{layout:?} {stats:?}");
        assert_eq!(hits[0].sha256.as_deref(), Some(HASH));
        assert_eq!(hits[0].integrity, Integrity::Structural);
        assert_eq!(bytes, original);
        let mut runs: Vec<Fragment> = Vec::new();
        for (sector, bytes) in layout.into_iter().zip(original.chunks(SECTOR)) {
            let offset = (LEAD + sector * SECTOR) as u64;
            if let Some(last) = runs.last_mut()
                && last.offset + last.size == offset
            {
                last.size += bytes.len() as u64;
            } else {
                runs.push(Fragment {
                    offset,
                    size: bytes.len() as u64,
                });
            }
        }
        if runs.len() == 1 {
            runs.clear();
        }
        assert_eq!(hits[0].fragments, runs);
    }
    let image = place(&original, [49, 8, 23, 15]);
    assert!(recover(&image, max - 1)?.1.is_empty());
    Ok(())
}

#[test]
fn progressive_can_join_in_a_table_but_skips_opaque_comments() -> io::Result<()> {
    for length in [320, 700] {
        let mut original = color();
        let mut comment = vec![0xff, 0xfe];
        comment.extend(((length - 2) as u16).to_be_bytes());
        comment.resize(length, b' ');
        original.splice(2..2, comment);
        assert!(checked(&original)?);
        let mut disk = original.clone();
        disk.splice(SECTOR..SECTOR, [0xa5; SECTOR]);
        let (_, hits, bytes) = recover(&disk, disk.len() as u64)?;
        if length == 320 {
            // The first boundary now lies inside a DC Huffman table.
            assert_eq!(hits[0].fragments.len(), 2);
            assert_eq!(bytes, original);
        } else {
            assert!(hits.is_empty());
        }
    }
    Ok(())
}

#[test]
fn progressive_rejects_ambiguous_sources_and_damaged_payloads() -> io::Result<()> {
    let original = color();
    let layout = [49, 8, 23, 15];
    for &sector in &layout[1..] {
        let mut image = place(&original, layout);
        let src = LEAD + sector * SECTOR;
        image.copy_within(src..src + SECTOR, LEAD + 33 * SECTOR);
        let (stats, hits, _) = recover(&image, image.len() as u64)?;
        assert!(hits.is_empty());
        assert_eq!((stats.fragment_ambiguous, stats.fragment_limited), (1, 0));
    }
    // Foreign bytes could pass a conventional JPEG marker walk.
    let mut image = place(&original, [8, 9, 10, 11]);
    image[LEAD + 10 * SECTOR..LEAD + 11 * SECTOR].fill(0xa5);
    assert!(recover(&image, image.len() as u64)?.1.is_empty());
    let image = place(&original[..original.len() - 2], layout);
    assert!(recover(&image, image.len() as u64)?.1.is_empty());
    Ok(())
}

#[test]
fn progressive_resplits_at_unaligned_scan_headers_and_entropy() -> io::Result<()> {
    let original = color();
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("disk.img");
    let dst = dir.path().join("assembled");
    let mut disk = vec![0xa5; 7000];
    // Across a Huffman segment, first refinement scan and restart marker.
    let mut start = 0;
    let mut runs = Vec::new();
    for (offset, end) in [
        (3200, 190),
        (1000, 1004),
        (5200, 1339),
        (2000, original.len()),
    ] {
        disk[offset..offset + end - start].copy_from_slice(&original[start..end]);
        runs.push(Fragment {
            offset: offset as u64,
            size: (end - start) as u64,
        });
        start = end;
    }
    fs::write(&path, disk)?;
    let checks = Checks {
        format: Some("jpg"),
        reorder: true,
        ..Checks::default()
    };
    let report = assemble(&path, &dst, &runs, checks, &Cancel::default())?;
    assert_eq!(report.orders_checked, 24);
    assert_eq!(report.fragments, runs);
    assert_eq!(report.sha256, HASH);
    assert_eq!(fs::read(dst)?, original);
    Ok(())
}

fn checked(bytes: &[u8]) -> io::Result<bool> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("in");
    let dst = dir.path().join("out");
    fs::write(&path, bytes)?;
    let runs = [Fragment {
        offset: 0,
        size: bytes.len() as u64,
    }];
    let checks = Checks {
        format: Some("jpg"),
        ..Checks::default()
    };
    match assemble(&path, &dst, &runs, checks, &Cancel::default()) {
        Ok(_) => {
            assert_eq!(fs::read(dst)?, bytes);
            Ok(true)
        }
        Err(e) if e.to_string().contains("format check failed") => {
            assert!(!dst.exists());
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

#[test]
fn progressive_rejects_broken_script_restart_padding_and_dimensions() -> io::Result<()> {
    let original = color();
    assert!(checked(&original)?);
    for (offset, byte) in [
        (235 + 7, 1),     // duplicate component in first DC scan
        (235 + 13, 0x10), // refinement before first DC transmission
        (319 + 7, 0),     // AC scan incorrectly includes DC
        (687 + 7, 5),     // duplicate initial transmission of coefficient 5
        (999 + 9, 0x10),  // missing refinement bit
        (1321 + 12, 1),   // DC refinement ends at AC position 1
        (1337, 0x3e),     // zero in alignment padding before RST0
        (1339, 0xd3),     // wrong restart sequence in DC refinement
        (1380 + 9, 0),    // repeated AC band
        (1668 + 6, 4),    // undefined Huffman selector
        (1668 + 9, 0x20), // skips successive approximation level
    ] {
        let mut damaged = original.clone();
        assert_ne!(damaged[offset], byte);
        damaged[offset] = byte;
        assert!(!checked(&damaged)?, "at {offset}");
        let image = place(&damaged, [8, 9, 10, 11]);
        assert!(
            recover(&image, image.len() as u64)?.1.is_empty(),
            "at {offset}"
        );
    }
    let mut huge = original;
    huge[163..167].fill(0xff);
    assert!(!checked(&huge)?);
    Ok(())
}

#[test]
fn progressive_dc_scans_use_the_selected_components_and_true_edges() -> io::Result<()> {
    // 17x9 YCbCr. Y has six real blocks and two dummy edge blocks.
    // The separate Y DC scan omits both dummies. An interleaved DC scan
    // of the two chroma components follows, then three AC scans.
    let mut b = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0];
    b.extend([1; 64]);
    b.extend([
        0xff, 0xc2, 0, 17, 8, 0, 9, 0, 17, 3, 1, 0x22, 0, 2, 0x11, 0, 3, 0x11, 0,
    ]);
    b.extend([0xff, 0xc4, 0, 38]);
    for table in [0, 16] {
        b.extend([table, 1]);
        b.extend([0; 16]);
    }
    b.extend([0xff, 0xda, 0, 8, 1, 1, 0, 0, 0, 0, 0x03]);
    let first = b.len() - 1;
    b.extend([0xff, 0xda, 0, 10, 2, 2, 0, 3, 0, 0, 0, 0, 0x0f]);
    for (id, entropy) in [(1, 0x03), (2, 0x3f), (3, 0x3f)] {
        b.extend([0xff, 0xda, 0, 8, 1, id, 0, 1, 63, 0, entropy]);
    }
    b.extend([0xff, 0xd9]);
    assert!(checked(&b)?);
    b[first] = 0;
    assert!(!checked(&b)?);
    Ok(())
}

// Two 8x8 grayscale blocks. DC code 0 means zero difference. The four
// three-bit AC codes encode EOB, a new coefficient, EOBRUN and ZRL.
fn gray() -> Vec<u8> {
    let mut b = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0];
    b.extend([1; 64]);
    b.extend([0xff, 0xc2, 0, 11, 8, 0, 8, 0, 16, 1, 1, 0x11, 0]);
    b.extend([0xff, 0xc4, 0, 41, 0, 1]);
    b.extend([0; 16]);
    b.extend([16, 0, 0, 4]);
    b.extend([0; 13]);
    b.extend([0, 1, 0x10, 0xf0]);
    for (start, end, approx, entropy) in [
        (0, 0, 1, &[0x3f][..]),
        (1, 63, 1, &[0x30, 0x43]), // +2 and -2 at AC position 1
        (0, 0, 0x10, &[0x7f]),
        // 011 1 skips 16 zeros and corrects AC 1. 001 0 inserts -1
        // at AC 18. 010 0 ends both blocks with one correction bit.
        (1, 63, 0x10, &[0x72, 0x47]),
    ] {
        b.extend([0xff, 0xda, 0, 8, 1, 1, 0, start, end, approx]);
        b.extend(entropy);
    }
    b.extend([0xff, 0xd9]);
    b
}

#[test]
fn progressive_zrl_corrections_and_eob_run_must_fit() -> io::Result<()> {
    let sample = gray();
    let end = sample.len();
    assert!(checked(&sample)?);
    let mut bad = sample.clone();
    bad[end - 3] |= 0x10; // EOBRUN 3 with two blocks left
    assert!(!checked(&bad)?);
    let mut bad = sample.clone();
    bad[end - 4] = 0x92; // unused three-bit Huffman code
    assert!(!checked(&bad)?);
    let mut bad = sample.clone();
    // Restart after the first block while an EOB run is pending.
    bad.splice(end - 14..end - 14, [0xff, 0xdd, 0, 4, 0, 1]);
    let pos = bad.len() - 3;
    bad.splice(pos..pos + 1, [0x4f, 0xff, 0xd0, 0x1f]);
    assert!(!checked(&bad)?);
    bad[pos] = 0x1f; // end only the current block before restarting
    assert!(checked(&bad)?);
    let mut reduced = sample[..end - 14].to_vec();
    reduced.extend([0xff, 0xd9]);
    assert!(!checked(&reduced)?);
    // The contiguous marker fallback still accepts deliberately reduced
    // precision. No fragment order can be inferred from that evidence.
    let image = place(&reduced, [8, 9, 10, 11]);
    let (_, hits, bytes) = recover(&image, image.len() as u64)?;
    assert!(hits[0].fragments.is_empty());
    assert_eq!(bytes, reduced);
    Ok(())
}

// 43x37 RGB with 4:2:0 sampling, ten scans and a three-MCU restart
// interval. Keep tests independent of a system JPEG library or encoder.
fn color() -> Vec<u8> {
    let hex = concat!(
        "ffd8ffe000104a46494600010100000100010000ffdb0043000604040504040605050506060607090e09",
        "09080809120d0d0a0e1512161615121414171a211c17181f1914141d271d1f2223252525161c292c2824",
        "2b21242524ffdb0043010606060908091109091124181418242424242424242424242424242424242424",
        "2424242424242424242424242424242424242424242424242424242424242424ffc20011080025002b03",
        "012200021101031101ffc400190000030101010000000000000000000000000304010205ffc400170100",
        "03010000000000000000000000000001020300ffdd00040003ffda000c030100021003100000014b9764",
        "82e563a82397d32aff00ffd0c7a7146f476190552c37ffd1a650abf1805ebf34337fffc4001f10000300",
        "02030003010000000000000000010203001204111314212223ffda00080101000105022745dbaaacbd69",
        "ffd0dfe4633d1097803fffd1fe2b965aae2f2133ffd2f721fa2ccdc5f73fffd3afa77bfe95743fffd404",
        "d28cd321f9179bff00ffd551f46bde36c73fffd6adbcda7d025a2b9fffd7f3fcd3a6596973ffd076d338",
        "84d8ca23933fffc400261100010303020505000000000000000000010002110321f01261132351d1e141",
        "8191b1c2ffda0008010301013f01b36cbd706764dad696d8efe17fffd0e180ddf3214446af8cea98e871",
        "931ec7c2ffd1a8c0da048ea3f2aad31ccdbb14fa4da4dd6c1731f52bffc4002711000102030509000000",
        "000000000000000100021191f003122241c10414213251526181b1ffda0008010201013f012e618839c5",
        "62049232af1192610392a6bfffd02d24c2abdc938bb1407d5b43886f06c65aafffd1b510bc47768adf0d",
        "e03a26b06f368cc82fffc4002e1000020103030105070500000000000000010211001221033141133261",
        "91b1d10422517181f0f14252a1c1e1ffda0008010100063f02f774c34f174606f028ded041965b723920",
        "7df9520d3653a4aa15c49cff0095ffd04b8a2b270013f7cd752e0ba9fba7b539f0a3034a267707faafff",
        "d1ea82f3d981b3d2b5f90db95bbcb3146d2cdbec73dd5fffd2ca2ba6f20e76fc52ac864041b40ba4f757",
        "53b13c155f4affd3bdee529c3349e339f950d255ede3e01b839a5d25916433fd0935ffd4e8b2dc01b622",
        "e8a524fba000f324784d15ebfb2e947e9d58bbcabfffd54426c0a30d881c0fcd19d5100928b026010693",
        "4d8edb1818f87a57ffd617b3e10183b6dfc734118485ce71e151a9ec5aacdb928b8affd76d59df4f68ef",
        "6a6d50b68325849cefcfd2adb392f9e013b57fffd0478edca11b629402c300e4dc778a1aa704fcfd6bff",
        "c40020100100020202030101010000000000000001112131410051617181f091d1ffda0008010100013f",
        "21b1084374585221d0095ddf00aa19ea506a337a2de1d0442120b918ed59b751cfffd01872c38e5dd48e",
        "531a661d0585c102344a2f2653b97d5f588772f2a5fef3ffd1876c634451449dcd1df9a5e4630d085597",
        "f0c7de2458644a88309aca19d1793fffd229251ee4220323f0312724ca6c2609219c3aa8eb20e085051a",
        "a97ca279ffd336d0c0a9740313213ac689125920514a130528bbd7ae79fa0ce03046983ce299ffd48b93",
        "5fa063c5c785ccbc2756432a2615d6637c70b3228bdf9e7ef3ffd5914025891b229149f438410ebb0013",
        "3d1dfb2eb8f232cdc28a3362d27a9ae7ffd6b3e8da65b302d3b25e71c0866419d00df3897daf6f215142",
        "07726b9fffd79515b79660f0e1c9bd36b31c3593716c368efec8356c654c8112b5cfffd0ab8be149d563",
        "e47f804540c44f67afd9e178162062456bc39fffda000c030100020003000000109d3b3fffd0fbef7fff",
        "d17218bfffc4001e1101010101000301000300000000000000011121310051614171a1c1ffda00080103",
        "01013f10411c359b49f1dfa2f45ede24201ed5fa53a5d33a0472df224ce2c8ff0039f46309cef7ffd00b",
        "0535d556b024d7313fa9ac7c48a0afa71597dda1dd06cfcf269be84b33634bf30922d7cfffd1eb020eae",
        "3aefbaf95c52a11482ccdf61bd80733cc22d0fba57f6ff009c0f3fffc4001c1101000300030101000000",
        "000000000000011121310041518161ffda0008010201013f1061d80b8e385cc6507ec0203107a0ea5cab",
        "6ac3d983a1e2ec866e683baaa49e011673ffd00dbdf72e98984a59c38a2678d2592d5aaa4a7835403059",
        "228a448aaee037d4f9010573ffd107d407c65098de4cc614bc6b450526f7767de513e07d5fb6bbef3fff",
        "c4001d10010101010101000301000000000000000111210031415161a1c1ffda0008010100013f10434c",
        "4a5502209a0316e802740792adba0aa1ae03a93a1c72b45381a537f23fffd00060a13728d07257c05e8d",
        "49b008aa05244a48321c83aa87b4fed07aaff3bfffd114a128014fb85a5a66b816e402f871500f1fb751",
        "2e40626f5541a049f4d04e3fffd266484204c0102c428d02d9351535da6118605ac4e83d4613e088dfe8",
        "f5f5ffd313cbf6fc28e388aa5f423513c613ea4a29562af92918cb6b350a165491e179ffd48a05100900",
        "22e881b6d62739281a2803024472112aa00e2620279a956ac4520993bfffd58d9b9d4e43434845723894",
        "22b8b05a682128200c721356f84d221ba0c625027fffd651c980bbd0d8a6b45d340f6060a4dc3c52a060",
        "5f4582e9150831c2cd6e6ef7ffd710ce79d42022c0d4430803c0aad4990af9ac70412e88e254649f0400",
        "0041f6c7f23fffd002dc3a5510d4f82928a409c577c0423039c4233cc45bcb0f80ea3c8007c01866fbdf",
        "ffd9",
    );
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}
