//! Synthetic structural fixtures. A non-aligned start and nonzero trailing
//! bytes exercise candidate-relative reads and precise contiguous extents.
use rescue::{Cancel, Event, Finding, Integrity, Options, run};
use std::io::Write;

fn scan(key: &str, sample: &[u8], tail: bool, partial: bool) -> Vec<Finding> {
    let mut image = tempfile::NamedTempFile::new().unwrap();
    image.write_all(&[0; 60]).unwrap();
    image.write_all(sample).unwrap();
    if tail {
        image.write_all(&[0xdd; 256]).unwrap();
    }
    let options = Options {
        formats: vec![key.into()],
        chunk_size: 61,
        threads: 2,
        partial,
        ..Options::default()
    };
    let mut found = Vec::new();
    run(image.path(), None, &options, &Cancel::default(), |event| {
        if let Event::Found(f) = event {
            found.push(f);
        }
    })
    .unwrap();
    found
}

fn check(key: &str, extension: &str, sample: &[u8]) {
    let found = scan(key, sample, true, false);
    assert_eq!(found.len(), 1, "{key} {found:?}");
    let f = &found[0];
    assert_eq!(
        (f.offset, f.size, f.extension.as_str(), f.integrity),
        (60, sample.len() as u64, extension, Integrity::Structural),
        "{key}"
    );
}

fn put(b: &mut [u8], p: usize, s: &[u8]) {
    b[p..p + s.len()].copy_from_slice(s);
}
fn le(b: &mut [u8], p: usize, n: u32) {
    put(b, p, &n.to_le_bytes());
}
fn be(b: &mut [u8], p: usize, n: u32) {
    put(b, p, &n.to_be_bytes());
}

#[test]
fn frame_runs_validate_lengths_rates_and_tags() {
    let mut mp3 = b"ID3\x04\0\0\0\0\0\x02xx".to_vec();
    for (code, len) in [(0x90, 417), (0x92, 418), (0xa0, 522)] {
        let mut frame = vec![0; len];
        put(&mut frame, 0, &[255, 251, code, 0]);
        mp3.extend(frame);
    }
    let mut tag = [0; 128];
    put(&mut tag, 0, b"TAG");
    mp3.extend(tag);
    check("mp3", "mp3", &mp3);
    check("mp3", "mp3", &mp3[12..]);
    let mut aac = [255, 241, 80, 128, 1, 31, 252, 1].repeat(3);
    check("aac", "aac", &aac);
    aac[10] = 84;
    assert!(scan("aac", &aac, true, false).is_empty());
    assert!(scan("mp3", b"ID3\x04\0\0\0\x80\0\0", true, false).is_empty());
    let mut amr = b"#!AMR\n".to_vec();
    amr.extend([4; 13]);
    check("amr", "amr", &amr);
    let mut wide = b"#!AMR-WB\n".to_vec();
    wide.extend([4; 18]);
    check("amr", "awb", &wide);
}

#[test]
fn flac_rejects_crc_damage_and_reports_truncation() {
    // Sixteen silent samples at 8 kHz, mono 16 bit, constant subframe.
    let mut flac =
        b"fLaC\x80\0\0\x22\x02\x40\x02\x40\0\0\x0c\0\0\x0c\x01\xf4\0\xf0\0\0\0\x10".to_vec();
    flac.extend([0; 16]);
    flac.extend([255, 248, 100, 8, 0, 15, 206, 0, 0, 0, 14, 133]);
    check("flac", "flac", &flac);
    assert!(scan("flac", &flac[..52], false, false).is_empty());
    let partial = scan("flac", &flac[..52], false, true);
    assert_eq!(
        (partial[0].integrity, partial[0].size),
        (Integrity::Partial, 52)
    );
    flac[50] ^= 1;
    assert!(scan("flac", &flac, true, true).is_empty());
}

#[test]
fn lossless_containers() {
    let mut ape = [0; 100];
    put(&mut ape, 0, b"MAC ");
    for (p, n) in [
        (4, 3990),
        (8, 52),
        (12, 24),
        (16, 4),
        (24, 20),
        (52, 2000),
        (56, 73728),
        (60, 20),
        (64, 1),
        (68, 0x20010),
        (72, 44100),
    ] {
        le(&mut ape, p, n);
    }
    check("ape", "ape", &ape);
    put(&mut ape, 24, &u64::MAX.to_le_bytes());
    assert!(scan("ape", &ape, true, false).is_empty());
    let mut wv = [0; 40];
    put(&mut wv, 0, b"wvpk");
    for (p, n) in [(4, 32), (8, 0x410), (12, 100), (20, 100), (24, 0x1800)] {
        le(&mut wv, p, n);
    }
    check("wv", "wv", &wv);
    let mut caf = [0; 70];
    put(&mut caf, 0, b"caff\0\x01\0\0desc");
    be(&mut caf, 16, 32);
    put(&mut caf, 20, &44100f64.to_be_bytes());
    put(&mut caf, 28, b"lpcm");
    be(&mut caf, 44, 1);
    put(&mut caf, 52, b"data");
    be(&mut caf, 60, 6);
    check("caf", "caf", &caf);
}

#[test]
fn asf_and_matroska() {
    let mut asf = [0; 262];
    put(
        &mut asf,
        0,
        b"\x30\x26\xb2\x75\x8e\x66\xcf\x11\xa6\xd9\x00\xaa\x00\x62\xce\x6c",
    );
    le(&mut asf, 16, 212);
    le(&mut asf, 24, 2);
    put(&mut asf, 28, &[1, 2]);
    put(
        &mut asf,
        30,
        b"\xa1\xdc\xab\x8c\x47\xa9\xcf\x11\x8e\xe4\0\xc0\x0c\x20\x53\x65",
    );
    le(&mut asf, 46, 104);
    le(&mut asf, 70, 262);
    put(
        &mut asf,
        134,
        b"\x91\x07\xdc\xb7\xb7\xa9\xcf\x11\x8e\xe6\0\xc0\x0c\x20\x53\x65",
    );
    le(&mut asf, 150, 78);
    put(
        &mut asf,
        158,
        b"\x40\x9e\x69\xf8\x4d\x5b\xcf\x11\xa8\xfd\0\x80\x5f\x5c\x44\x2b",
    );
    put(
        &mut asf,
        212,
        b"\x36\x26\xb2\x75\x8e\x66\xcf\x11\xa6\xd9\0\xaa\0\x62\xce\x6c",
    );
    le(&mut asf, 228, 50);
    check("asf", "wma", &asf);
    le(&mut asf, 150, 77);
    assert!(scan("asf", &asf, true, false).is_empty());
    for (name, ext) in [("matroska", "mkv"), ("webm", "webm")] {
        let n = name.len() as u8;
        let mut m = vec![26, 69, 223, 163, 131 + n, 66, 130, 128 + n];
        m.extend(name.as_bytes());
        m.extend([
            24, 83, 128, 103, 146, 21, 73, 169, 102, 129, 0, 22, 84, 174, 107, 129, 0, 31, 67, 182,
            117, 129, 0,
        ]);
        check("mkv", ext, &m);
        m[12 + n as usize] = 255;
        assert!(scan("mkv", &m, true, false).is_empty());
    }
}

#[test]
fn packet_containers() {
    let mut rm = [0; 98];
    put(&mut rm, 0, b".RMF");
    be(&mut rm, 4, 18);
    be(&mut rm, 14, 3);
    put(&mut rm, 18, b"PROP");
    be(&mut rm, 22, 50);
    put(&mut rm, 68, b"DATA");
    be(&mut rm, 72, 30);
    be(&mut rm, 78, 1);
    be(&mut rm, 86, 12);
    check("rm", "rm", &rm);
    let mut flv = [0; 29];
    put(&mut flv, 0, b"FLV\x01\x01");
    be(&mut flv, 5, 9);
    put(&mut flv, 13, &[9, 0, 0, 1]);
    be(&mut flv, 25, 12);
    check("flv", "flv", &flv);
    flv[28] = 11;
    assert!(scan("flv", &flv, true, false).is_empty());
    let mpg = [
        0, 0, 1, 186, 33, 0, 1, 0, 1, 195, 51, 103, 0, 0, 1, 224, 0, 3, 128, 0, 0, 0, 0, 1, 185,
    ];
    check("mpg", "mpg", &mpg);
    let stream = [
        0, 0, 1, 179, 10, 0, 120, 19, 0, 0, 32, 0, 0, 0, 1, 0, 0, 0, 1, 1, 0, 0, 1, 183,
    ];
    check("mpg", "mpg", &stream);
}

#[test]
fn swf_uses_real_compressed_extent() {
    let fws = b"FWS\x09\x10\0\0\0\x08\0\0\x0c\x01\0\0\0";
    check("swf", "swf", fws);
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&fws[8..]).unwrap();
    let mut cws = fws[..8].to_vec();
    cws[0] = b'C';
    cws.extend(encoder.finish().unwrap());
    check("swf", "swf", &cws);
    *cws.last_mut().unwrap() ^= 1;
    assert!(scan("swf", &cws, true, false).is_empty());
}

#[test]
fn image_headers_and_pixel_extents() {
    check("djv", "djv", b"AT&TFORM\0\0\0\x10DJVUINFO\0\0\0\x04abcd");
    check("icns", "icns", b"icns\0\0\0\x14ic08\0\0\0\x0cabcd");
    check("pnm", "ppm", b"P6\n# rgb\n1 1\n255\n #\n");
    check("pnm", "pbm", b"P4 9 1\n\0\0");
    check("pnm", "pgm", b"P5 1 1 65535\n\0\0");
    let mut pcx = [0; 130];
    put(&mut pcx, 0, &[10, 5, 1, 8]);
    pcx[8] = 1;
    pcx[65] = 1;
    pcx[66] = 2;
    pcx[128] = 194;
    check("pcx", "pcx", &pcx);
    pcx[128] = 195;
    assert!(scan("pcx", &pcx, true, false).is_empty());
    let mut psb = [0; 45];
    put(&mut psb, 0, b"8BPS\0\x02");
    psb[13] = 1;
    psb[17] = 1;
    psb[21] = 1;
    psb[23] = 8;
    psb[25] = 1;
    check("psb", "psb", &psb);
    let mut dpx = [0; 1668];
    put(&mut dpx, 0, b"SDPX");
    be(&mut dpx, 4, 1664);
    put(&mut dpx, 8, b"V2.0");
    be(&mut dpx, 16, 1668);
    be(&mut dpx, 768, 1);
    be(&mut dpx, 772, 1);
    be(&mut dpx, 776, 1);
    check("dpx", "dpx", &dpx);
    let mut raf = [0; 128];
    put(&mut raf, 0, b"FUJIFILMCCD-RAW ");
    for (p, n) in [(84, 108), (88, 4), (92, 112), (96, 8), (100, 120), (104, 8)] {
        be(&mut raf, p, n);
    }
    put(&mut raf, 108, &[255, 216, 255]);
    check("raf", "raf", &raf);
}

#[test]
fn jpeg2000_box_bounds() {
    let mut b = b"\0\0\0\x0cjP  \r\n\x87\n\0\0\0\x14ftypjp2 \0\0\0\0jp2 ".to_vec();
    b.extend(b"\0\0\0\x1ejp2h\0\0\0\x16ihdr\0\0\0\x01\0\0\0\x01\0\x03\x07\x07\0\0");
    b.extend(b"\0\0\0\x0ejp2c\xff\x4f\xff\x51\xff\xd9");
    check("jp2", "jp2", &b);
    *b.last_mut().unwrap() = 0;
    assert!(scan("jp2", &b, true, false).is_empty());
}

fn ole(size: usize, name: &str, mini: bool) -> Vec<u8> {
    const END: u32 = 0xffff_fffe;
    let sectors = if mini { 2 } else { 4096 / size };
    let mut b = vec![0; size * (3 + sectors)];
    put(&mut b, 0, b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1");
    b[24] = 0x3e;
    b[26] = if size == 512 { 3 } else { 4 };
    put(&mut b, 28, &[254, 255, size.trailing_zeros() as u8, 0, 6]);
    b[40] = u8::from(size == 4096);
    le(&mut b, 44, 1);
    le(&mut b, 48, 1);
    le(&mut b, 56, 4096);
    le(&mut b, 60, if mini { 2 } else { END });
    le(&mut b, 64, u32::from(mini));
    le(&mut b, 68, END);
    b[80..512].fill(255);
    b[size..size * 2].fill(255);
    le(&mut b, size, 0xffff_fffd);
    le(&mut b, size + 4, END);
    for i in 0..sectors {
        let n = if mini || i == sectors - 1 {
            END
        } else {
            i as u32 + 3
        };
        le(&mut b, size + 8 + i * 4, n);
    }
    for (i, name) in ["Root Entry", name].iter().enumerate() {
        let base = size * 2 + 128 * i;
        for (j, c) in name.bytes().enumerate() {
            b[base + 2 * j] = c;
        }
        b[base + 64] = 2 * (name.len() + 1) as u8;
        b[base + 66] = if i == 0 { 5 } else { 2 };
        b[base + 67] = 1;
        b[base + 68..base + 80].fill(255);
    }
    let root = size * 2;
    le(&mut b, root + 76, 1);
    if mini {
        le(&mut b, root + 116, 3);
        le(&mut b, root + 120, 64);
        le(&mut b, root + 128 + 120, 32);
        b[size * 3..size * 4].fill(255);
        le(&mut b, size * 3, END);
    } else {
        le(&mut b, root + 116, END);
        le(&mut b, root + 128 + 116, 2);
        le(&mut b, root + 128 + 120, 4096);
    }
    b
}

#[test]
fn ole_regular_mini_and_cyclic_chains() {
    for (name, ext) in [
        ("Workbook", "xls"),
        ("PowerPoint Document", "ppt"),
        ("WordDocument", "doc"),
        ("Unknown", "ole"),
    ] {
        check("doc", ext, &ole(512, name, false));
    }
    check("doc", "xls", &ole(4096, "Book", false));
    let mut small = ole(512, "Workbook", true);
    check("doc", "xls", &small);
    le(&mut small, 512 * 3, 0);
    assert!(scan("doc", &small, true, false).is_empty());
    let mut damaged = ole(512, "WordDocument", false);
    le(&mut damaged, 512 + 8, 2);
    assert!(scan("doc", &damaged, true, false).is_empty());
    let mut damaged = ole(512, "WordDocument", false);
    le(&mut damaged, 512 + 4, 1);
    assert!(scan("doc", &damaged, true, false).is_empty());
}

#[test]
fn rtf_ignores_escaped_and_binary_group_delimiters() {
    check(
        "rtf",
        "rtf",
        br"{\rtf1\ansi {\b bold} \'7d \{ \} \bin3 }}}tail}",
    );
    assert!(scan("rtf", br"{\rtf1\bin9999999999 }", true, false).is_empty());
}

#[test]
fn transport_streams_validate_packet_spacing_and_psi() {
    for (key, prefix) in [("ts", 0), ("m2ts", 4)] {
        let stride = 188 + prefix;
        let mut b = vec![255; stride * 5];
        for i in 0..5 {
            put(&mut b, prefix + i * stride, &[71, 65, 0, 16 + i as u8]);
        }
        put(
            &mut b,
            prefix,
            &[71, 64, 0, 16, 0, 0, 176, 13, 0, 1, 193, 0, 0],
        );
        check(key, key, &b);
        b[prefix + stride] = 0;
        assert!(scan(key, &b, true, false).is_empty());
    }
}

#[test]
fn exr_scanline_table_rejects_aliases() {
    let mut b = vec![118, 47, 49, 1, 2, 0, 0, 0];
    b.extend(b"compression\0compression\0\x01\0\0\0\0");
    b.extend(b"channels\0chlist\0\x13\0\0\0Y\0");
    b.extend([0; 17]);
    b.extend(b"dataWindow\0box2i\0\x10\0\0\0");
    b.extend([0; 12]);
    b.extend([1, 0, 0, 0, 0]);
    let table = b.len();
    let start = table as u64 + 16;
    b.extend((start + 10).to_le_bytes());
    b.extend(start.to_le_bytes());
    for y in [1, 0] {
        b.extend([y, 0, 0, 0, 2, 0, 0, 0, 0, 0]);
    }
    check("exr", "exr", &b);
    put(&mut b, table, &start.to_le_bytes());
    assert!(scan("exr", &b, true, false).is_empty());
}

#[test]
fn streaming_flac_checks_every_frame_despite_unknown_sample_count() {
    // A pipe encoder leaves STREAMINFO's sample count at zero.
    let mut flac =
        b"fLaC\x80\0\0\x22\x02\x40\x02\x40\0\0\x0c\0\0\x0c\x01\xf4\0\xf0\0\0\0\0".to_vec();
    flac.extend([0; 16]);
    flac.extend([255, 248, 100, 8, 0, 15, 206, 0, 0, 0, 14, 133]);
    check("flac", "flac", &flac);
    assert_eq!(scan("flac", &flac, false, false)[0].size, flac.len() as u64);
    let frame = flac[42..].to_vec();
    flac.extend(&frame[..3]);
    assert!(scan("flac", &flac, false, false).is_empty());
    flac.extend(&frame[3..]); // duplicate frame zero
    assert!(scan("flac", &flac, true, false).is_empty());
    flac[50] ^= 1;
    assert!(scan("flac", &flac, true, false).is_empty());
}

fn ogg_page(serial: u32, sequence: u32, flags: u8, payload: &[u8]) -> Vec<u8> {
    let mut page = b"OggS\0".to_vec();
    page.push(flags);
    page.extend([0; 8]);
    page.extend(serial.to_le_bytes());
    page.extend(sequence.to_le_bytes());
    page.extend([0; 4]);
    if payload.is_empty() {
        page.push(0);
    } else {
        page.extend([1, payload.len().try_into().unwrap()]);
        page.extend(payload);
    }
    let mut crc = 0u32;
    for &b in &page {
        crc ^= u32::from(b) << 24;
        for _ in 0..8 {
            crc = (crc << 1) ^ if crc >> 31 == 1 { 0x04c11db7 } else { 0 };
        }
    }
    le(&mut page, 22, crc);
    page
}

#[test]
fn multiplexed_ogg_waits_for_both_streams_and_checks_continuations() {
    let mut data = ogg_page(1, 0, 2, b"\x01vorbis");
    data.extend(ogg_page(2, 0, 2, b"\x80theora"));
    data.extend(ogg_page(1, 1, 0, &[0xaa; 255]));
    data.extend(ogg_page(2, 1, 4, b"image"));
    let end = ogg_page(1, 2, 5, b"audio");
    let full = [&data[..], &end].concat();
    let files = scan("ogg", &full, true, false);
    assert_eq!(files.len(), 1);
    let f = &files[0];
    assert_eq!(
        (f.offset, f.size, f.extension.as_str(), f.integrity),
        (60, full.len() as u64, "ogv", Integrity::Checksum)
    );
    let mut bad_crc = end.clone();
    bad_crc[22] ^= 1;
    for broken in [
        bad_crc,
        ogg_page(1, 2, 4, b"audio"),
        ogg_page(1, 3, 5, b"audio"),
        ogg_page(1, 2, 5, &[42; 255]),
        ogg_page(2, 2, 4, b"audio"),
        ogg_page(1, 2, 5, b""),
    ] {
        let corrupt = [&data[..], &broken].concat();
        assert!(scan("ogg", &corrupt, false, false).is_empty());
    }
    let mut single = ogg_page(1, 0, 2, b"OpusHead");
    single.extend(ogg_page(1, 1, 4, b""));
    assert_eq!(
        scan("ogg", &single, true, false)[0].size,
        single.len() as u64
    );
}

#[test]
fn exr_tiled_levels_reject_wrong_coordinates_and_impossible_grids() {
    // 3x2 luminance, 2x2 tiles. The rightmost tile is one pixel wide.
    for (mode, extra) in [
        (0, vec![]),
        (0x11, vec![(0, 1, 1, 4), (0, 2, 2, 2)]),
        (
            2,
            vec![(0, 1, 0, 4), (0, 0, 1, 4), (1, 0, 1, 2), (0, 1, 1, 2)],
        ),
    ] {
        let mut b = vec![118, 47, 49, 1, 2, 2, 0, 0];
        b.extend(b"compression\0compression\0\x01\0\0\0\0");
        b.extend(b"channels\0chlist\0\x13\0\0\0Y\0");
        for field in [1i32, 0, 1, 1] {
            b.extend(field.to_le_bytes());
        }
        b.extend(b"\0dataWindow\0box2i\0\x10\0\0\0");
        let window = b.len();
        for field in [0i32, 0, 2, 1] {
            b.extend(field.to_le_bytes());
        }
        b.extend(b"tiles\0tiledesc\0\x09\0\0\0");
        let desc = b.len();
        b.extend([2, 0, 0, 0, 2, 0, 0, 0, mode, 0]);
        let table = b.len();
        let mut tiles = vec![(0u32, 0, 0, 8), (1, 0, 0, 4)];
        tiles.extend(extra);
        b.resize(table + tiles.len() * 8, 0);
        let first = b.len();
        for (i, (x, lx, ly, bytes)) in tiles.into_iter().enumerate().rev() {
            let off = b.len() as u64;
            put(&mut b, table + i * 8, &off.to_le_bytes());
            for field in [x, 0, lx, ly, bytes] {
                b.extend(field.to_le_bytes());
            }
            b.resize(b.len() + bytes as usize, 0);
        }
        check("exr", "exr", &b);
        assert!(scan("exr", &b[..b.len() - 1], false, false).is_empty());
        for at in [
            5,
            desc,
            desc + 4,
            desc + 8,
            table,
            first,
            first + 4,
            first + 8,
            first + 12,
        ] {
            let mut bad = b.clone();
            bad[at] ^= 2;
            assert!(
                scan("exr", &bad, false, false).is_empty(),
                "mode {mode} at {at}"
            );
        }
        le(&mut b, window + 8, i32::MAX as u32);
        le(&mut b, window + 12, i32::MAX as u32);
        assert!(scan("exr", &b, false, false).is_empty());
    }
}
