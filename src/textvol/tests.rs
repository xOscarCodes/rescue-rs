use super::*;
use crate::Cancel;
use std::io::Write;

fn parse(key: &str, b: &[u8]) -> Probe {
    let mut f = tempfile::tempfile()?;
    f.write_all(b"unrelated-image-prefix")?;
    f.write_all(b)?;
    f.write_all(&[0xff; 128])?;
    let cancel = Cancel::default();
    let out = probe(key, &View::new(&f, 22, b.len() as u64, &cancel)?)?;
    if let Some(found) = &out {
        assert!(prefilter(key, b));
        assert!((1..=b.len() as u64).contains(&found.size));
    }
    Ok(out)
}

fn found(key: &str, b: &[u8], ext: &str, len: usize, integrity: Integrity) {
    let result = parse(key, b)
        .unwrap()
        .unwrap_or_else(|| panic!("expected {ext} from {key}"));
    assert_eq!(result.extension, ext);
    assert_eq!(result.size, len as u64, "{ext}");
    assert_eq!(result.integrity, integrity, "{ext}");
}

#[test]
fn volume_ext_group_and_size() {
    let mut data = vec![0; 65536 + 2];
    let sb = 1024;
    data[sb + 4] = 16;
    data[sb + 24] = 2;
    data[sb + 32] = 16;
    data[sb + 56..sb + 58].copy_from_slice(&[0x53, 0xef]);
    found("ext2", &data, "ext2", 65536, Integrity::Structural);
    data[sb + 90] = 1;
    assert!(parse("ext2", &data).unwrap().is_none());
    data[sb + 90] = 0;
    data[sb + 12] = 17;
    assert!(parse("ext2", &data).unwrap().is_none());
    data[sb + 12] = 0;
    data[sb + 96] = 0x80;
    data[sb + 339] = 0x80;
    assert!(parse("ext2", &data).unwrap().is_none());
}

#[test]
fn fat12_boot_and_truncation() {
    let mut data = vec![0; 512 * 100];
    data[0] = 0xeb;
    data[2] = 0x90;
    data[12] = 2;
    data[13] = 1;
    data[14] = 1;
    data[16] = 2;
    data[17] = 16;
    data[19] = 100;
    data[21] = 0xf0;
    data[22] = 1;
    data[510..512].copy_from_slice(&[0x55, 0xaa]);
    found("fat", &data, "fat", data.len(), Integrity::Structural);
    assert_eq!(
        parse("fat", &data[..512]).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
    data[13] = 3;
    assert!(parse("fat", &data).unwrap().is_none());
    data[13] = 1;
    data[20] = 8;
    assert!(parse("fat", &data).unwrap().is_none());
}

#[test]
fn dbase3_schema_and_end_byte() {
    let mut b = vec![0; 65];
    b[..5].copy_from_slice(&[3, 124, 4, 27, 2]);
    b[8] = 65;
    b[10] = 5;
    b[32..36].copy_from_slice(b"NAME");
    b[43] = b'C';
    b[48] = 4;
    b[64] = 13;
    b.extend_from_slice(b" Fred*Joan\x1aPAD");
    found("dbf", &b, "dbf", 76, Integrity::Structural);
    b[75] = 0;
    found("dbf", &b, "dbf", 75, Integrity::Structural);
    b[48] = 3;
    assert!(parse("dbf", &b).unwrap().is_none());
    b[2] = 13;
    assert!(!prefilter("dbf", &b));
}

#[test]
fn ecryptfs_marker_metadata_and_legacy_cap() {
    let mut b = vec![0; 2 << 20];
    b[..8].copy_from_slice(&4097u64.to_be_bytes());
    b[8..12].copy_from_slice(&0x12345678u32.to_be_bytes());
    b[12..16].copy_from_slice(&(0x12345678u32 ^ 0x3c81b7f5).to_be_bytes());
    found(
        "ecryptfs",
        &b,
        "ecryptfs",
        4097 + (1 << 20),
        Integrity::Estimated,
    );
    b[16] = 3;
    b[19] = 2;
    b[22] = 16;
    b[25] = 2;
    found("ecryptfs", &b, "ecryptfs", 4 * 4096, Integrity::Structural);
    b[12] ^= 1;
    assert!(!prefilter("ecryptfs", &b));
    assert!(parse("ecryptfs", &b).unwrap().is_none());
}

#[test]
fn gsm_whole_frames_across_reads() {
    let mut b = vec![0; 33 * 720];
    for (i, frame) in b.as_chunks_mut::<33>().0.iter_mut().enumerate() {
        frame[0] = 0xd0 + (i % 16) as u8;
    }
    b[705 * 33] = 0;
    found("gsm", &b, "gsm", 705 * 33, Integrity::Structural);
    b[14 * 33] = 0;
    assert!(parse("gsm", &b).unwrap().is_none());
    assert!(!prefilter("gsm", &[0xd4; 512]));
}

#[test]
fn txt_noise_and_classification() {
    let data = "Small details of the weather and the road ahead.\n".repeat(80);
    let mut b = data.as_bytes().to_vec();
    b.extend_from_slice(b"\0not text");
    found("txt", &b, "txt", data.len(), Integrity::Estimated);
    for (s, ext) in [
        ("@ECHO OFF\nping\n", "bat"),
        ("#!/usr/bin/python3\nprint(3)\n", "py"),
        ("#include <stdio.h>\n", "c"),
        ("import math\n", "py"),
        ("import java.time;\n", "java"),
        ("[autorun]\nopen=test\n", "inf"),
        ("\\begin{document}\n", "tex"),
    ] {
        found("txt", s.as_bytes(), ext, s.len(), Integrity::Estimated);
    }
    let rows = "a;b;c\n".repeat(10);
    found(
        "txt",
        rows.as_bytes(),
        "csv",
        rows.len(),
        Integrity::Estimated,
    );
    assert!(!prefilter("txt", &[b'x'; 512]));
    assert!(!prefilter("txt", &[0; 512]));
    let mut fill = vec![b'a'; 2048];
    fill[1] = b'\n';
    assert!(parse("txt", &fill).unwrap().is_none());
    let noise: Vec<u8> = (0..2048)
        .map(|i| if i % 88 == 0 { 10 } else { 32 + (i % 95) as u8 })
        .collect();
    assert!(parse("txt", &noise).unwrap().is_none());
}

#[test]
fn emlx_skips_body_and_trims_plist() {
    let body = "Return-Path: <example@localhost>\n\ntest\n";
    let message = format!("{}\n{}<plist><dict/></plist>\n", body.len(), body);
    found(
        "txt",
        format!("{message}tail").as_bytes(),
        "emlx",
        message.len(),
        Integrity::Structural,
    );
}

#[test]
fn qualified_text_signatures() {
    for (key, s, ext) in [
        ("snz", "DEFAULT\r\nfoo.snz\n", "snz"),
        ("fasttxt", "package com.example;\nclass Main {}", "java"),
        ("fasttxt", "package My::Module;\n", "pm"),
        ("fasttxt", "solid a\nfacet normal 0.0 1.0 0.0\n", "stl"),
        ("fasttxt", "#!/bin/bash\necho\n", "sh"),
        ("fasttxt", "00ABSC V10 header\n", "dc"),
        (
            "fasttxt",
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nEND:VCALENDAR\r\n",
            "ics",
        ),
        (
            "fasttxt",
            "DatasetHeader Begin\nDatasetHeader End\r\n",
            "ers",
        ),
    ] {
        let level = if matches!(ext, "ics" | "ers") {
            Integrity::Structural
        } else {
            Integrity::Estimated
        };
        found(key, format!("{s}\0garbage").as_bytes(), ext, s.len(), level);
    }
    assert!(parse("snz", b"DEFAULT\nbland").unwrap().is_none());
    for s in [
        "solid body\n",
        "package no_terminator\n",
        "From this time onward, this should look like a short message but has no sender",
        "DatasetHeader Begin\n",
        "#EXTM3U\0",
    ] {
        assert!(parse("fasttxt", s.as_bytes()).unwrap().is_none(), "{s}");
    }
}

#[test]
fn html_boundary_and_rtf_binary() {
    let mut b = b"<!DOCTYPE html><html>".to_vec();
    b.resize(2046, b' ');
    b.extend_from_slice(b"</hTmL>\r\nnext");
    found("fasttxt", &b, "html", b.len() - 4, Integrity::Structural);
    let rtf = b"{\\rtf1\\ansi {test}\\} \\bin3 }\0{end}\r\nextra";
    found("fasttxt", rtf, "rtf", rtf.len() - 5, Integrity::Structural);
    assert!(parse("fasttxt", b"{\\rtf1\\ansi {test}").unwrap().is_none());
}

#[test]
fn xml_variants_and_invalid_closures() {
    for (s, ext) in [
        (
            "<?xml version=\"1.0\"?><gpx version=\"1\"><!-- </gpx> --><trk/></gpx>",
            "gpx",
        ),
        (
            "<?xml version=\"1.0\"?><!DOCTYPE plist SYSTEM \"local\"><plist><dict/></plist>\n",
            "plist",
        ),
        (
            "\u{feff}<?xml version='1.0'?><Archive name=\"Root\"/>",
            "ghx",
        ),
        (
            "<?xml version=\"1.0\"?><office:document xmlns:office='o'/>",
            "fods",
        ),
        (
            "<?xml version=\"1.0\"?><root><Version>QBFSD</Version></root>",
            "fst",
        ),
        (
            "<svg xmlns=\"http://www.w3.org/2000/svg\"><![CDATA[</svg>]]></svg>\r\n",
            "svg",
        ),
        ("<BackupMeta Version=\"2\"></BackupMeta>", "vbm"),
        ("<smil></smil>", "smil"),
        ("<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"></x:xmpmeta>", "xmp"),
    ] {
        found(
            "fasttxt",
            format!("{s}another<file/>").as_bytes(),
            ext,
            s.len(),
            Integrity::Structural,
        );
    }
    for s in [
        "<?xml version='1.0'?><a></b>",
        "<?xml version='1.0'?><a b=>",
        "<smil><child/>",
        "<?xml version='1.0'?>",
    ] {
        assert!(parse("fasttxt", s.as_bytes()).unwrap().is_none(), "{s}");
    }
}

#[test]
fn utf16_split_surrogate_and_symantec() {
    let mut xml = "<?xml version=\"1.0\" encoding=\"UTF-16\"?><root>".to_owned();
    xml.push_str(&"x".repeat(1023 - xml.len()));
    xml.push_str("🌏東京</root>\r\n");
    let mut b: Vec<u8> = format!("\u{feff}{xml}")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    b.extend_from_slice(b"trailing");
    found("fasttxt", &b, "xml", b.len() - 8, Integrity::Structural);
    let mut header: Vec<u8> =
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?><!--GETRSFileHeaderSize=0x00000800-->"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
    header.resize(2048, 0);
    found("xml", &header, "xml", 2048, Integrity::Estimated);
    assert!(parse("xml", &header[..511]).unwrap().is_none());
}

#[test]
fn probe_io_and_short_prefixes() {
    use std::sync::atomic::AtomicU64;
    let mut image = tempfile::tempfile().unwrap();
    let mut data = b"<?xml version='1.0'?><sample>".to_vec();
    data.resize(8192, b'x');
    data.extend_from_slice(b"</sample>");
    image.write_all(&data).unwrap();
    let cancel = Cancel::default();
    let remaining = AtomicU64::new(4096);
    let view = View::new(&image, 0, data.len() as u64, &cancel)
        .unwrap()
        .with_probe_budget(&remaining);
    let err = probe("fasttxt", &view).unwrap_err();
    assert!(err.to_string().contains("budget"));
    cancel.cancel();
    assert!(probe("txt", &view).is_err());
    for key in [
        "txt", "dbf", "fat", "ecryptfs", "gsm", "ext2", "xml", "snz", "fasttxt",
    ] {
        assert!(prefilter(key, &[]));
        for length in [0, 1, 3, 8, 31, 64] {
            assert!(parse(key, &data[..length]).unwrap().is_none());
        }
    }
}

#[test]
fn fat16_and_fat32_sizes() {
    for (sectors, length, fat32) in [(16_384u32, 64u32, false), (100_000, 800, true)] {
        let mut b = [0u8; 512];
        b[0] = 0xe9;
        b[12] = 2;
        b[13] = 1;
        b[14] = 32;
        b[16] = 2;
        b[21] = 0xf8;
        b[32..36].copy_from_slice(&sectors.to_le_bytes());
        if fat32 {
            b[36..40].copy_from_slice(&length.to_le_bytes());
            b[44] = 2;
        } else {
            b[17] = 16;
            b[22] = length as u8;
        }
        b[510..512].copy_from_slice(&[0x55, 0xaa]);
        let mut image = tempfile::tempfile().unwrap();
        image.write_all(&b).unwrap();
        let size = u64::from(sectors) * 512;
        image.set_len(size).unwrap();
        let cancel = Cancel::default();
        let view = View::new(&image, 0, size, &cancel).unwrap();
        assert_eq!(probe("fat", &view).unwrap().unwrap().size, size);
        b[44] = 1;
        b[17] = 0;
        assert!(parse("fat", &b).unwrap().is_none());
    }
}

#[test]
fn ascii_stl_requires_complete_finite_triangles_and_matching_end() {
    let facet = " facet normal 0 0 1\n  outer loop\n   vertex 0 0 0\n   vertex 1.0e-2 0 0\n   vertex 0 1 0\n  endloop\n endfacet\n";
    let body = format!("solid plane\n{}endsolid plane\n", facet.repeat(400));
    for good in [body.clone(), body.replace('\n', "\r\n")] {
        let bytes = format!("{good}unrelated text");
        found(
            "fasttxt",
            bytes.as_bytes(),
            "stl",
            good.len(),
            Integrity::Structural,
        );
    }
    for bad in [
        body.replacen("vertex 0 1 0", "vertex 0 NaN 0", 1),
        body.replacen("vertex 0 1 0", "", 1),
        body.replacen("endloop", "endsolid plane", 1),
        body.replace("endsolid plane", "endsolid other"),
        body.replacen("outer loop", &" ".repeat(1025), 1),
        body.replace("endsolid plane", ""),
    ] {
        found(
            "fasttxt",
            bad.as_bytes(),
            "stl",
            bad.len(),
            Integrity::Estimated,
        );
    }
}
