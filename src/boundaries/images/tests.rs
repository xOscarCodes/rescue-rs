use super::*;
use std::io::Write;

fn parse(key: &str, b: &[u8]) -> Option<u64> {
    let mut f = tempfile::tempfile().unwrap();
    f.write_all(&[0; 31]).unwrap();
    f.write_all(b).unwrap();
    let c = crate::Cancel::default();
    let v = View::new(&f, 31, b.len() as u64, &c).unwrap();
    boundary(key, &v).unwrap()
}

fn check(key: &str, b: &[u8]) {
    let mut padded = b.to_vec();
    padded.extend([0xad; 79]);
    assert_eq!(parse(key, &padded), Some(b.len() as u64), "{key}");
    assert_eq!(parse(key, &b[..b.len() - 1]), None, "cut {key}");
}

fn put(b: &mut [u8], p: usize, data: &[u8]) {
    b[p..p + data.len()].copy_from_slice(data);
}

#[test]
fn x3f_cross_window_directory_requires_complete_distinct_sections() {
    let dir = 65534;
    let mut b = vec![0; dir];
    put(&mut b, 0, b"FOVb\0\0\x02\0");
    b[28] = 32;
    b[32] = 24;
    put(&mut b, 40, b"SECi\0\0\x02\0");
    b[56] = 32;
    b[60] = 24;
    put(&mut b, 128, b"SECp");
    put(&mut b, 1024, b"SECd"); // false marker inside data
    b.extend(b"SECd\0\0\x02\0");
    b.extend(2u32.to_le_bytes());
    for (off, len, kind) in [(128u32, 65534u32 - 128, b"PROP"), (40, 88, b"IMA2")] {
        b.extend(off.to_le_bytes());
        b.extend(len.to_le_bytes());
        b.extend(kind);
    }
    b.extend((dir as u32).to_le_bytes());
    check("x3f", &b);
    for i in [56, 128, dir + 28, dir + 36] {
        let mut bad = b.clone();
        bad[i] = if i == dir + 28 { 89 } else { 0 };
        assert_eq!(parse("x3f", &bad), None);
    }
}

fn chunk(b: &mut Vec<u8>, name: &[u8], data: &[u8]) {
    b.extend(0x0abecedau32.to_le_bytes());
    b.extend((name.len() as u32).to_le_bytes());
    b.extend((data.len() as u64).to_le_bytes());
    b.extend(name);
    b.extend(data);
}

#[test]
fn nd2_map_checks_names_addresses_lengths_and_both_footer_copies() {
    let name = b"ImageDataSeq|0!";
    let mut v = [0; 64];
    put(&mut v, 0, b"Ver3.0");
    let mut b = vec![];
    chunk(&mut b, b"ND2 FILE SIGNATURE CHUNK NAME01!", &v);
    b.resize(4096, 0);
    chunk(&mut b, name, &[5; 24]);
    b.resize(8192, 0);
    let mut map = name.to_vec();
    map.extend(4096u64.to_le_bytes());
    map.extend(24u64.to_le_bytes());
    let mut footer = b"ND2 CHUNK MAP SIGNATURE 0000001!".to_vec();
    footer.extend(8192u64.to_le_bytes());
    map.extend(&footer);
    map.extend([0; 151]);
    map.extend(&footer);
    chunk(&mut b, b"ND2 FILEMAP SIGNATURE NAME 0001!", &map);
    check("nd2", &b);
    for i in [
        4096 + 16,
        8192 + 8,
        8192 + 48 + name.len(),
        8192 + 48 + name.len() + 16 + 32,
        b.len() - 1,
    ] {
        let mut bad = b.clone();
        bad[i] ^= 0xff;
        assert_eq!(parse("nd2", &bad), None);
    }
}

fn xcf(compression: u8, tile: &[u8]) -> Vec<u8> {
    // One 4 x 2 grayscale layer and a single tile.
    let mut b = b"gimp xcf file\0".to_vec();
    let words = |out: &mut Vec<u8>, values: &[u32]| {
        for x in values {
            out.extend(x.to_be_bytes());
        }
    };
    words(&mut b, &[4, 2, 1, 17, 1]);
    b.push(compression);
    words(&mut b, &[0, 0, 55, 0, 0]);
    words(&mut b, &[4, 2, 2, 0, 0, 0, 87, 0]);
    words(&mut b, &[4, 2, 1, 107, 0]);
    words(&mut b, &[4, 2, 123, 0]);
    b.extend(tile);
    b
}

#[test]
fn xcf_tile_boundaries_validate_runs_offsets_and_zlib() {
    use flate2::{Compression, write::ZlibEncoder};
    check("xcf", &xcf(0, &[1; 8]));
    check("xcf", &xcf(1, &[3, 1, 252, 2, 3, 4, 5]));
    check("xcf", &xcf(1, &[127, 0, 8, 15]));
    let mut z = ZlibEncoder::new(vec![], Compression::default());
    z.write_all(&[1; 8]).unwrap();
    let mut packed = xcf(2, &z.finish().unwrap());
    check("xcf", &packed);
    *packed.last_mut().unwrap() ^= 1;
    assert_eq!(parse("xcf", &packed), None);
    for tile in [&[8, 1][..], &[128, 0, 0, 7, 0], &[127, 0, 9, 0]] {
        assert_eq!(parse("xcf", &xcf(1, tile)), None);
    }
    for i in [46, 82, 102, 118] {
        let mut corrupt = xcf(0, &[0; 8]);
        corrupt[i] ^= 1;
        assert_eq!(parse("xcf", &corrupt), None);
    }
}

fn pict() -> Vec<u8> {
    let mut b = vec![0; 552];
    put(&mut b, 518, &[0, 16, 0, 64, 0, 17, 2, 255, 12, 0, 255, 254]);
    b
}

#[test]
fn pict_endpic_must_follow_complete_word_aligned_records() {
    let mut b = pict();
    b.extend([0, 0xa1, 1, 1, 0, 3, 0, 255, 5, 0]);
    b.extend([0, 0x31, 0, 0, 0, 0, 0, 10, 0, 14]);
    b.extend([0, 255]);
    check("pct", &b);
    b[557] = 30;
    assert_eq!(parse("pct", &b), None);
    let mut b = pict();
    b.extend([0, 0x98, 0, 8, 0, 0, 0, 0, 0, 1, 0, 64]);
    b.extend([0; 18]);
    b.extend([2, 249, 255, 0, 0, 255]);
    check("pct", &b);
    b[583] = 248;
    assert_eq!(parse("pct", &b), None);
}

#[test]
fn red_requires_trailer_and_frame_index_agreement() {
    let mut b = b"\0\0\0\x0cRED2\0\0R2".to_vec();
    b.extend(b"\0\0\0\x10REDVabcdefgh");
    b.extend(b"\0\0\0\x0cRDVO\0\0\0\x0c");
    b.extend(b"\0\0\0\x38REOF");
    b.resize(96, 0);
    b[51] = 28;
    b[67] = 1;
    check("r3d", &b);
    for pos in [39, 51, 67] {
        let mut bad = b.clone();
        bad[pos] = 0;
        assert_eq!(parse("r3d", &bad), None);
    }
}

#[test]
fn raw_strips_require_vendor_geometry_and_declared_lengths() {
    for (key, magic, tags, length) in [
        (
            "orf",
            b"IIRS",
            [256u16, 257, 258, 259, 273, 277, 278, 279],
            42,
        ),
        ("rw2", b"IIU\0", [2, 3, 8, 10, 11, 273, 278, 279], 32),
    ] {
        let mut b = magic.to_vec();
        b.extend(8u32.to_le_bytes());
        b.extend(8u16.to_le_bytes());
        for tag in tags {
            let value: u32 = match tag {
                2 | 256 => 14,
                3 | 257 | 278 => 2,
                8 | 277 | 259 => 1,
                10 | 258 => 12,
                11 => 34316,
                273 => 128,
                279 => length,
                _ => unreachable!(),
            };
            b.extend(tag.to_le_bytes());
            b.extend(4u16.to_le_bytes());
            b.extend(1u32.to_le_bytes());
            b.extend(value.to_le_bytes());
        }
        b.resize(128 + length as usize, 0);
        check(key, &b);
        b[102] = 1;
        assert_eq!(parse(key, &b), None);
        b[102] = length as u8;
        b[106] = 8;
        assert_eq!(parse(key, &b), None);
    }
}

#[test]
fn cancelled_reads_propagate() {
    let f = tempfile::tempfile().unwrap();
    let c = crate::Cancel::default();
    c.cancel();
    let v = View::new(&f, 0, 1024, &c).unwrap();
    assert!(boundary("xcf", &v).is_err());
}

#[test]
fn xcf_wide_offsets_edge_tile_and_dummy_level() {
    // v011, 16-bit grayscale with one full-width tile and a 1-pixel edge.
    let mut b = b"gimp xcf v011\0".to_vec();
    let words = |out: &mut Vec<u8>, values: &[u32]| {
        for x in values {
            out.extend(x.to_be_bytes());
        }
    };
    let pointers = |out: &mut Vec<u8>, values: &[u64]| {
        for x in values {
            out.extend(x.to_be_bytes());
        }
    };
    words(&mut b, &[65, 1, 1, 250, 0, 0]);
    pointers(&mut b, &[62, 0, 0]);
    words(&mut b, &[65, 1, 2, 0, 0, 0]);
    pointers(&mut b, &[102, 0]);
    words(&mut b, &[65, 1, 2]);
    pointers(&mut b, &[138, 300, 0]);
    words(&mut b, &[65, 1]);
    pointers(&mut b, &[170, 298, 0]);
    b.extend([5; 130]);
    words(&mut b, &[32, 0, 0]);
    check("xcf", &b);
    for i in [29, 113, 122, 154, 311] {
        let mut bad = b.clone();
        bad[i] ^= 1;
        assert_eq!(parse("xcf", &bad), None);
    }
}

#[test]
fn packed_thumbnail_and_camera_payloads() {
    check(
        "xv",
        b"P7 332\n#IMGINFO: sample\n#END_OF_COMMENTS\n2 2 255\n\0\x01\x02\x03",
    );
    assert_eq!(parse("xv", b"P7 332\n2 2 256\n1234"), None);
    let mut qkt = vec![0; 738 + 640 * 480 * 3 / 8];
    put(&mut qkt, 0, b"qktk\0\0\0\x08");
    put(&mut qkt, 544, &480u16.to_be_bytes());
    put(&mut qkt, 546, &640u16.to_be_bytes());
    put(&mut qkt, 552, &30u16.to_be_bytes());
    check("qkt", &qkt);
    qkt[546] = 0;
    assert_eq!(parse("qkt", &qkt), None);

    let mut rdc = vec![0; 512 + 120 * 90 * 2 + 1316 * 1032 / 8 * 10];
    put(
        &mut rdc,
        0,
        b"DSC-Image\r\nHDR=512\r\nX  =1316\r\nY  =1032\r\nTX =120\r\nTY =90\r\nEOHD\r\n",
    );
    check("rdc", &rdc);
    rdc[15] = b'X';
    assert_eq!(parse("rdc", &rdc), None);
}
