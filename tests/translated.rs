//! End-to-end checks with byte layouts independent of the generated rules.
use rescue::{Cancel, Event, Finding, Integrity, Options, run, verify};
use std::{fs, io};

fn carve(
    bytes: &[u8],
    keys: &[&str],
    chunk: usize,
    threads: usize,
    partial: bool,
) -> io::Result<Vec<Finding>> {
    let dir = tempfile::tempdir()?;
    let image = dir.path().join("source");
    let out = dir.path().join("recovered");
    fs::write(&image, bytes)?;
    let mut files = vec![];
    let opts = Options {
        formats: keys.iter().map(|s| s.to_string()).collect(),
        threads,
        chunk_size: chunk,
        partial,
        ..Options::default()
    };
    run(&image, Some(&out), &opts, &Cancel::default(), |e| {
        if let Event::Found(f) = e {
            files.push(f)
        }
    })?;
    for f in &files {
        assert_ne!(f.integrity, Integrity::Estimated);
        assert_eq!(
            fs::read(out.join(f.filename.as_ref().unwrap()))?,
            bytes[f.offset as usize..(f.offset + f.size) as usize]
        );
    }
    assert!(verify(&out)?.ok());
    assert_eq!(fs::read(&image)?, bytes);
    Ok(files)
}

#[test]
fn interleaved_rules_with_nonzero_anchors_and_overlapping_worker_windows() -> io::Result<()> {
    let mut volume = vec![0; 20 * 2048];
    let desc = &mut volume[32768..];
    desc[..7].copy_from_slice(b"\x01CD001\x01");
    desc[80..88].copy_from_slice(&[20, 0, 0, 0, 0, 0, 0, 20]);
    desc[128..132].copy_from_slice(&[0, 8, 8, 0]);
    let mut blend = b"BLENDER-V301DATA".to_vec();
    blend.extend(4u32.to_be_bytes());
    blend.extend([0; 16]);
    blend.extend(b"ENDB"); // a marker in the body must be ignored
    blend.extend(b"ENDB");
    blend.extend([0; 20]);
    let mut shape = vec![0; 100];
    shape[2..4].copy_from_slice(b"'\n");
    shape[27] = 50;
    shape[28..30].copy_from_slice(&[232, 3]);
    let fixed = b"323382b3c4f1c6d20123456789abcdef";
    let raw = [
        b"prefix".as_slice(),
        &volume,
        &blend,
        &shape,
        fixed,
        b"tail",
    ]
    .concat();
    let keys = ["iso", "blend", "shp", "key"];
    let serial = carve(&raw, &keys, 8192, 1, false)?;
    assert_eq!(serial, carve(&raw, &keys, 211, 4, false)?);
    let layout: Vec<_> = serial
        .iter()
        .map(|f| (f.offset, f.size, f.extension.as_str()))
        .collect();
    assert_eq!(
        layout,
        [
            (6, 40960, "iso"),
            (40966, 64, "blend"),
            (41030, 100, "shp"),
            (41130, 32, "key")
        ]
    );
    // Mismatched endian halves invalidate an ISO descriptor.
    volume[32768 + 84] = 1;
    assert!(carve(&volume, &["iso"], 16384, 1, true)?.is_empty());
    Ok(())
}

#[test]
fn footer_crosses_search_window_and_must_precede_a_second_header() -> io::Result<()> {
    let mut doc = b"  0\r\nSECTION".to_vec();
    doc.resize(doc.len() + 65535, b' ');
    doc.extend(b"\nEOF\r\n");
    let image = [b"  0\r\nSECTIONbad".as_slice(), &doc, b"tail"].concat();
    let f = carve(&image, &["dxf"], 73, 3, false)?;
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].offset, 15);
    assert_eq!(f[0].size as usize, doc.len());
    Ok(())
}

#[test]
fn index_and_footer_crc_are_required_for_xz() -> io::Result<()> {
    // Empty XZ stream from Python lzma.compress(b"").
    let xz = [
        253, 55, 122, 88, 90, 0, 0, 4, 230, 214, 180, 70, 0, 0, 0, 0, 28, 223, 68, 33, 31, 182,
        243, 125, 1, 0, 0, 0, 0, 4, 89, 90,
    ];
    let f = carve(&[xz.as_slice(), b"YZ"].concat(), &["xz"], 2, 2, false)?;
    assert_eq!((f.len(), f[0].size), (1, 32));
    for index in [8, 16, 20, 26] {
        let mut broken = xz;
        broken[index] ^= 1;
        assert!(carve(&broken, &["xz"], 31, 1, false)?.is_empty());
    }
    Ok(())
}

#[test]
fn overflows_malformed_blocks_and_truncation_remain_distinct() -> io::Result<()> {
    let mut raw = b"PaFiLe\0\x04....".to_vec();
    raw.extend(u64::MAX.to_le_bytes());
    raw.extend(b"BLENDER-Z301ENDB");
    raw.extend(b"FLhd\x06\0\0\0......FLdt\x20\0\0\0short");
    let keys = ["pa", "blend", "flp"];
    assert!(carve(&raw, &keys, 9, 2, false)?.is_empty());
    let f = carve(&raw, &keys, 9, 2, true)?;
    assert_eq!(f.len(), 1);
    assert_eq!(
        (f[0].integrity, f[0].extension.as_str(), f[0].size),
        (Integrity::Partial, "flp", 27)
    );
    Ok(())
}

#[test]
fn short_headers_alone_do_not_establish_a_structural_result() -> io::Result<()> {
    let bytes = b"\x60\xea...\x00\x01\x00\x00\x00........\xe0\xa5......LJ00000000TAPE.............";
    let f = carve(bytes, &["arj", "ttf", "aseprite", "ab", "bkf"], 3, 2, false)?;
    assert!(f.is_empty());
    Ok(())
}
