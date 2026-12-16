use super::*;
use std::io::Write;

fn parse(key: &str, bytes: &[u8]) -> Probe {
    let mut f = tempfile::tempfile().unwrap();
    f.write_all(bytes).unwrap();
    probe(
        key,
        &View::new(&f, 0, bytes.len() as u64, &crate::Cancel::default()).unwrap(),
    )
}

fn exact(key: &str, bytes: &[u8], ext: &str) {
    let mut padded = bytes.to_vec();
    padded.extend_from_slice(&[0; 20]);
    let result = parse(key, &padded).unwrap().unwrap();
    assert_eq!(result.size, bytes.len() as u64, "{key}");
    assert_eq!(result.extension, ext);
    assert_eq!(result.integrity, Integrity::Structural)
}

fn put(b: &mut [u8], offset: usize, data: &[u8]) {
    b[offset..offset + data.len()].copy_from_slice(data)
}
fn le(b: &mut [u8], offset: usize, n: u32) {
    put(b, offset, &n.to_le_bytes())
}
fn be(b: &mut [u8], offset: usize, n: u32) {
    put(b, offset, &n.to_be_bytes())
}
fn file(n: usize, id: &[u8]) -> Vec<u8> {
    let mut b = vec![0; n];
    put(&mut b, 0, id);
    b
}
fn estimated(key: &str, b: &[u8], n: usize, ext: &str) {
    let result = parse(key, b).unwrap().unwrap();
    assert_eq!(result.size, n as u64);
    assert_eq!(result.extension, ext);
    assert_eq!(result.integrity, Integrity::Estimated);
}
fn reject(key: &str, b: &[u8]) {
    assert!(parse(key, b).unwrap().is_none(), "{key}");
}

#[test]
fn contiguous_records() {
    let mut blue = file(69, b"BLUE \0\x10\0");
    le(&mut blue, 12, 5);
    put(&mut blue, 37, b"BLUE");
    exact("bvr", &blue, "bvr");
    let mut dad = file(36, b"DHAV");
    put(&mut dad, 20, b"DHAV");
    le(&mut dad, 12, 20);
    le(&mut dad, 32, 16);
    exact("dad", &dad, "dad");
    dad[12] = 15;
    reject("dad", &dad);
    let mut idx = file(96, b"RT60");
    for i in [24, 48, 72] {
        put(&mut idx, i, b"RT60")
    }
    exact("idx", &idx, "idx");
    idx[24] = 0;
    reject("idx", &idx);
}

#[test]
fn video_segments_and_atoms() {
    let mut b = file(564, b"MLVI");
    le(&mut b, 4, 52);
    put(&mut b, 52, b"VIDF");
    le(&mut b, 56, 512);
    exact("mlv", &b, "mlv");
    b[24] = 1;
    exact("mlv", &b[..52], "m01");
    b[26] = 1;
    reject("mlv", &b);
    let mut red = file(20, b"\0\0\0\x0cRED1\0\0R1\0\0\0\x08REOB");
    exact("r3d", &red, "r3d");
    red[7] = b'2';
    reject("r3d", &red);
    red[11] = b'2';
    estimated("r3d", &red, 20, "r3d");
    exact(
        "mdat",
        b"\0\0\0\x01mdat\0\0\0\0\0\0\0\x14data\0\0\0\x08moov",
        "mov",
    );
    reject("mdat", b"der.mdat\" anim=\"");
    reject("mdat", b"\0\0\0\x07mdat");
}

#[test]
fn dif_block_ids_both_standards() {
    for (flag, size) in [(128, 144_000), (0, 120_000)] {
        let mut b = file(size, b"\x1f\x07\0\0\0xxx");
        b[3] = flag;
        for i in (1..size).step_by(80) {
            b[i] = 7
        }
        exact("dv", &b, "dv");
        b[size - 79] = 3;
        reject("dv", &b);
    }
}

#[test]
fn mxf_ber_partition_offsets() {
    let ul = b"\x06\x0e\x2b\x34\x02\x05\x01\x01\x0d\x01\x02\x01\x01\x02\x04\0";
    let mut b = file(225, ul);
    put(&mut b, 16, &[0x84, 0, 0, 0, 80]);
    be(&mut b, 49, 128);
    put(&mut b, 128, ul);
    b[141] = 4;
    b[144] = 80;
    exact("mxf", &b, "mxf");
    b[144] = 0x80;
    reject("mxf", &b);
    b[52] = 18;
    reject("mxf", &b);
}

#[test]
fn aligned_backups_and_migration() {
    let mut b = file(1536, b"SPFI\0\x02\0\0A\0\0\0");
    b[1025] = 1;
    exact("spf", &b, "spf");
    b[1032] = 1;
    assert_eq!(
        parse("spf", &b).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
    b.fill(0);
    put(&mut b, 0, b"\xce\x24\xb9\xa2\x20\0\0");
    estimated("tib", &b, 512, "tib");
    put(&mut b, 1529, b"\0\0\x20\xa2\xb9\x24\xce");
    exact("tib", &b, "tib");
    put(&mut b, 0, b"\xb4\x6ehD");
    estimated("tib", &b, 1536, "tib");
    let mut b = file(87, b"1giM\x02\0\0\0");
    put(&mut b, 52, b"MRTS");
    le(&mut b, 60, 3);
    exact("mig", &b, "mig");
    b[52] = 0;
    reject("mig", &b);
}

#[test]
fn dovecot_and_cross_buffer_vault() {
    let mut b = vec![0; DOVECOT + 2];
    reject("dovecot", &b);
    assert!(!prefilter("dovecot", &b));
    b[DOVECOT + 1] = 1;
    estimated("dovecot", &b, b.len(), "dovecot");
    b[500] = 1;
    assert!(!prefilter("dovecot", &b[..512]));
    reject("dovecot", &b);
    let mut b = file(65_550, b"SafeBootEncVol1\0\x01\x01");
    b.extend_from_slice(b"-abcd-0123-4567-1234567890ab\0");
    exact("vault", &b, "vault");
}

#[test]
fn nickfile_and_embroidery() {
    let mut b = file(72, b"\x0d\xf0\xad\xba\x0a");
    for (i, n) in [(12, 1), (16, 2), (20, 3), (36, 31), (52, 4)] {
        le(&mut b, i, n)
    }
    exact("nk2", &b, "nk2");
    b[52] = 5;
    reject("nk2", &b);
    b[36] = 17;
    reject("nk2", &b);
    let mut b = file(86, b"Compucon EOS Design File");
    put(&mut b, 25, b"First");
    le(&mut b, 41, 5);
    put(&mut b, 58, b"ConnectionInfo");
    exact("che", &b, "che");
    b[41] = 0;
    reject("che", &b);
}

#[test]
fn design_master_pages_and_contiguous_objects() {
    let mut b = file(12288, &0x0606edf5d81d46e5bd31efe7fe74b71du128.to_be_bytes());
    put(&mut b, 16, b"DOCUMENT");
    b.copy_within(..24, 4096);
    b[4096 + 24] = 1;
    b[4096 + 264] = 7;
    b[4096 + 280] = 2;
    put(
        &mut b,
        8192,
        &0xde39397951884b6c8e63eef8aee0dd38u128.to_be_bytes(),
    );
    le(&mut b, 8192 + 24, 14);
    put(
        &mut b,
        8192 + 46,
        &0xfdcedb70f7864b4fa4d3c728b3417106u128.to_be_bytes(),
    );
    exact("indd", &b, "indd");
    b[8192 + 46] = 0;
    reject("indd", &b);
    b[264] = 9;
    reject("indd", &b);
}

#[test]
fn picture_wrapped_lengths_and_preferences() {
    let mut b = vec![0; 65536 + 600];
    put(&mut b, 522, &[0, 17, 2, 255, 12, 0]);
    b[513] = 88;
    b[65536 + 599] = 255;
    exact("pct", &b, "pct");
    b[515] = 1;
    reject("pct", &b);
    let mut win = file(16386, b"\xef\xbb\xbfOpera Preferences version 2.1");
    win[32..].fill(b' ');
    win.extend_from_slice("鳴=1\r\n".as_bytes());
    let len = win.len();
    win.extend_from_slice(b"\0garbage");
    estimated("win", &win, len, "win");
}

#[test]
fn paged_filemaker_and_freehand() {
    let mut b = file(
        9000,
        b"\x00\x01\x00\x00\x00\x02\x00\x01\x00\x05\x00\x02\x00\x02\xc0HBAM7",
    );
    reject("fp7", &b);
    put(&mut b, 0x20d, b"HBAM");
    put(&mut b, 0x21e, b"Pro 12");
    estimated("fp7", &b, 8192, "fmp12");
    put(&mut b, 0, b"AGD1\xbe\xb8\xbb\xce");
    be(&mut b, 8, 4100);
    estimated("fh5", &b, 8196, "fh5");
    be(&mut b, 8, 11);
    reject("fh5", &b);
}

#[test]
fn camera_tables_and_false_footer() {
    reject("crw", b"II");
    let mut b = file(80, b"II\x1a\0\0\0HEAPCCDR");
    put(&mut b, 32, &[10, 48]);
    b[64] = 1;
    put(&mut b, 66, &[10, 48]);
    le(&mut b, 76, 38);
    exact("crw", &b, "crw");
    b[6] = 0;
    reject("crw", &b);
    let mut b = file(100, b"IIRO\x08\0\0\0\x02\0");
    for (pos, tag, value) in [(10, 273u16, 60), (22, 279, 40)] {
        put(&mut b, pos, &tag.to_le_bytes());
        b[pos + 2] = 4;
        le(&mut b, pos + 4, 1);
        le(&mut b, pos + 8, value);
    }
    exact("orf", &b, "orf");
    put(&mut b, 0, b"IIU\0");
    estimated("rw2", &b, 100, "rw2");
    le(&mut b, 34, 8);
    reject("rw2", &b);
    put(&mut b, 0, b"IIRS");
    estimated("orf", &b, 100, "orf");
}

fn cards(rows: &[&str]) -> Vec<u8> {
    let mut buf = vec![32; 2880];
    for (i, s) in rows.iter().enumerate() {
        put(&mut buf, i * 80, s.as_bytes())
    }
    buf
}

#[test]
fn fits_hdus_and_checksum() {
    let mut b = cards(&[
        "SIMPLE  = T",
        "BITPIX  = 8",
        "NAXIS   = 1",
        "NAXIS1  = 5",
        "CHECKSUM= '3NRAANP93NPAANP9'",
        "DATASUM = '0'",
        "END",
    ]);
    b.resize(5760, 0);
    assert_eq!(
        parse("fits", &b).unwrap().unwrap().integrity,
        Integrity::Checksum
    );
    b[2879] = 33;
    reject("fits", &b);
    b[2879] = 32;
    b[3000] = 1;
    reject("fits", &b);
    b[3000] = 0;
    b.extend(cards(&[
        "XTENSION= 'BINTABLE'",
        "BITPIX  = 8",
        "NAXIS   = 2",
        "NAXIS1  = 80",
        "NAXIS2  = 36",
        "PCOUNT  = 3",
        "GCOUNT  = 1",
        "END",
    ]));
    b.resize(14400, 0);
    exact("fits", &b, "fits");
    put(&mut b, 5760 + 240, b"NAXIS1  = 18446744073709551615");
    reject("fits", &b);
}

#[test]
fn descriptor_tables_and_pdb_records() {
    let mut b = file(50, b"\x0e\x03\x13\x01\0\x01");
    be(&mut b, 6, 22);
    be(&mut b, 14, 40);
    be(&mut b, 18, 9);
    b[23] = 1;
    exact("hdf", &b, "hdf");
    be(&mut b, 24, 4);
    reject("hdf", &b);
    for eol in ["\n", "\r\n"] {
        let mut b = format!(
            "{:<50}01-JAN-24   1ABC              {eol}{:<80}{eol}",
            "HEADER", "END"
        )
        .into_bytes();
        exact("pdb", &b, "pdb");
        b[52] = 0;
        reject("pdb", &b);
    }
}

#[test]
fn snagit_embedded_compound() {
    const END: u32 = 0xffff_fffe;
    let mut b = file(24 + 11 * 512, b"\xcbTSCSNAG");
    let ole = &mut b[24..];
    put(ole, 0, b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1");
    put(ole, 26, &[3, 0, 254, 255, 9, 0, 6]);
    for (i, n) in [(44, 1), (48, 1), (56, 4096), (60, END), (68, END)] {
        le(ole, i, n)
    }
    ole[80..1024].fill(255);
    le(ole, 512, 0xffff_fffd);
    le(ole, 516, END);
    for i in 2..10 {
        le(ole, 512 + 4 * i, if i == 9 { END } else { i as u32 + 1 })
    }
    for (i, name) in ["Root Entry", "Snag"].iter().enumerate() {
        let base = 1024 + 128 * i;
        for (j, c) in name.bytes().enumerate() {
            ole[base + 2 * j] = c
        }
        ole[base + 64] = (name.len() * 2 + 2) as u8;
        ole[base + 66] = if i == 0 { 5 } else { 2 };
        le(ole, base + 116, if i == 0 { END } else { 2 });
    }
    le(ole, 1024 + 128 + 120, 4096);
    exact("snag", &b, "snag");
    le(&mut b, 24 + 520, 2);
    reject("snag", &b);
}

#[test]
fn propagate_cancel_and_budget_exhaustion() {
    let f = tempfile::tempfile().unwrap();
    let cancel = crate::Cancel::default();
    let budget = std::sync::atomic::AtomicU64::new(0);
    let v = View::new(&f, 0, 4096, &cancel)
        .unwrap()
        .with_probe_budget(&budget);
    assert_eq!(probe("spf", &v).unwrap_err().kind(), io::ErrorKind::Other);
    cancel.cancel();
    assert_eq!(probe("spf", &v).unwrap_err().to_string(), "cancelled");
}

#[test]
fn freehand_dictionary_and_record_references() {
    let mut b = file(4096, b"AGD1\xbe\xb8\xbb\xce");
    be(&mut b, 8, 4096);
    b.extend([0, 2, 0, 0]);
    b.extend([0, 4, 0, 0]);
    b.extend(b"Path\0\0\0");
    let second = b.len();
    b.extend([0, 7, 0, 0]);
    b.extend(b"Layer\0more\0\0");
    let count = b.len();
    b.extend(5000u32.to_be_bytes());
    for _ in 0..2500 {
        b.extend([0, 4, 0, 7]);
    }
    exact("fh5", &b, "fh5");
    let mut short = b.clone();
    short.pop();
    estimated("fh5", &short, 8192, "fh5");
    for (index, value) in [
        (second + 1, 4),
        (second - 1, b'x'),
        (count, 0xff),
        (b.len() - 1, 9),
    ] {
        let mut corrupt = b.clone();
        corrupt[index] = value;
        estimated("fh5", &corrupt, 8192, "fh5");
    }
    // Arbitrary unknown names cannot establish a recognized drawing type.
    put(&mut b, 4104, b"Misc");
    put(&mut b, second + 4, b"Other");
    estimated("fh5", &b, 8192, "fh5");
}
