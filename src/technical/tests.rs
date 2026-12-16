use super::*;
use crate::Cancel;
use std::io::Write;

fn check(key: &str, data: &[u8]) -> Probe {
    let mut file = tempfile::tempfile()?;
    file.write_all(b"prefix")?;
    file.write_all(data)?;
    probe(
        key,
        &View::new(&file, 6, data.len() as u64, &Cancel::default())?,
    )
}

fn put(b: &mut [u8], pos: usize, data: &[u8]) {
    b[pos..pos + data.len()].copy_from_slice(data);
}

fn accepts(key: &str, b: &[u8], name: &str, size: u64, integrity: Integrity) {
    let got = check(key, b)
        .unwrap()
        .unwrap_or_else(|| panic!("rejected {key}"));
    assert_eq!(
        (got.extension.as_str(), got.size, got.integrity),
        (name, size, integrity),
        "{key}"
    );
}

#[test]
fn secondary_checks() {
    // The outer scanner has already matched the signature. Exercise each
    // independent secondary check once valid and once with one byte changed.
    type Case<'a> = (&'a str, &'a [(usize, &'a [u8])], usize, u8);
    let cases: &[Case] = &[
        ("3dm", &[(24, b"     70")], 29, b'x'),
        ("ado", &[(1, &[1])], 0, 1),
        ("afdesign", &[(8, b"nsrP")], 8, 1),
        ("ahn", &[(0, b"dbf\0")], 0, 1),
        ("ari", &[(12, &[1]), (20, &[12]), (24, &[8])], 20, 0),
        ("dar", &[(14, b"TS")], 15, b'T'),
        ("dbn", &[(504, b"[HEADER]")], 511, 0),
        ("ddf", &[(3, &[4]), (16, &[96]), (25, &[2])], 24, 1),
        ("ddf", &[(3, &[5]), (16, &[128]), (25, &[16])], 3, 3),
        ("dmp", &[(11, b"2")], 11, 0),
        ("ds2", &[(38, b"240506000000240506123456")], 61, 0),
        ("dss", &[(38, b"240506000000240506123456")], 39, 0),
        ("dsstore", &[(10, &[1]), (18, &[1]), (14, &[1])], 10, 2),
        ("dump", &[(0, b"PGDMP"), (8, &[4])], 8, 33),
        ("dump", &[(0, &[1]), (24, b"\x6b\xea")], 0, 2),
        ("dvr", &[(8, b"XVID")], 8, 0),
        ("exs", &[(16, b"TBOS")], 19, 0),
        ("fob", &[(0, b"Codeunit "), (1000, b"NAVNL")], 1003, 0),
        ("gho", &[(8, &[1, 1])], 15, 1),
        ("gpx", &[(8, b"hHh\xcdL\0\x01\x80")], 10, 0),
        (
            "hds",
            &[(20, &[1]), (24, &[2]), (28, &[1]), (36, &[8])],
            36,
            0,
        ),
        (
            "ibd",
            &[(25, &[8]), (0xc063, b"infimum"), (0xc070, b"supremum")],
            0xc077,
            0,
        ),
        ("it", &[(0, b"IMPM")], 60, 1),
        ("ldf", &[(22, &[2, 0, 99])], 22, 1),
        ("luks", &[(7, b"\x01aes")], 8, 0),
        ("luks", &[(7, &[2]), (14, &[64]), (72, b"sha256")], 14, 63),
        ("mat", &[(124, b"\0\x01IM")], 127, 0),
        ("maxis", &[(0, b"DBPF")], 7, 1),
        ("mcd", &[(14, b"Vectorworks")], 1, 1),
        ("mdf", &[(22, &[1, 0, 99])], 22, 2),
        ("mk5", &[(28, b"\0@\x1cF")], 28, 1),
        ("nd2", &[(51, b"1")], 51, 0),
        ("nds", &[(12, b"NTRK")], 15, b'J'),
        ("nsf", &[(16, b"%\x85")], 16, 0),
        ("prd", &[(13, b"\xdb\xe4@"), (21, b"\xdb\xe4@")], 23, 0),
        ("ptb", &[(4, &[4])], 4, 5),
        ("reg", &[(0, b"CREG"), (9, &[4]), (1024, b"RGDB")], 1024, 0),
        ("reg", &[(0, b"regf")], 28, 2),
        ("rvl", &[(4, &[1])], 11, 1),
        ("v2i", &[(20, &[19, 4, 8])], 22, 0),
        (
            "vmdk",
            &[(0, b"KDMV"), (20, &[128]), (45, &[2]), (64, &[16])],
            44,
            1,
        ),
        ("vmdk", &[(0, b"COWD"), (16, &[32])], 16, 0),
        ("x3f", &[(28, &[2]), (32, &[3]), (36, &[90])], 36, 91),
        ("xcf", &[(17, &[1]), (21, &[1])], 25, 3),
        ("xv", &[(7, b"# Hi")], 9, 0),
        (
            "z2d",
            &[
                (40, b"\xc3@"),
                (48, b"\xc3@"),
                (56, b"\xbf@"),
                (64, b"\xbf@"),
                (72, b"\xb7@"),
            ],
            72,
            0,
        ),
        ("zpr", &[(76, b"RPZ")], 78, 0),
    ];
    for &(key, edits, bad, replacement) in cases {
        let mut b = vec![0; 65536];
        for &(i, data) in edits {
            put(&mut b, i, data);
        }
        accepts(key, &b, key, 65536, Integrity::Estimated);
        b[bad] = replacement;
        assert!(check(key, &b).unwrap().is_none(), "{key}");
    }
}

#[test]
fn extension_mapping_and_short_weak_matches() {
    for (key, pos, data, name) in [
        ("amd", 0, b"Licom-APS File V1.19".as_slice(), "atd"),
        ("amd", 0, b"Licom-APS Tool File V1.08", "att"),
        ("amd", 0, b"Licom-APS Tool File V1.09", "amt"),
        ("cdt", 0, b"\xee", "cdl"),
        ("cdt", 0, b"\xef", "cdd"),
        ("myi", 0, b"\xfe\xfe\x07\x01", "myi"),
        ("myi", 0, b"\xfe\x01\x07\x09\0\0", "frm"),
        ("steuer2014", 8, &[21, 0, 0, 0, 21], "steuer2017"),
        ("wld", 11, &[1], "map"),
        ("wld", 11, &[3], "plr"),
    ] {
        let mut b = [0; 512];
        put(&mut b, pos, data);
        accepts(key, &b, name, 512, Integrity::Estimated);
    }
    for (key, data) in [
        ("myi", b"\xfe\x01".as_slice()),
        ("myi", b"\xfe\x01\x06\x09\0\0"),
        ("xfs", b"IN"),
        ("z2d", &[0; 42]),
    ] {
        assert!(check(key, data).unwrap().is_none());
    }
}

#[test]
fn minimums_caps_and_truncation() {
    let mut b = [0; 512];
    for (key, offset) in [("cow", 64), ("afdesign", 32), ("dsstore", 12)] {
        put(&mut b, 0, b"QFI\xfb\0\0\0\x02nsrP");
        if key != "afdesign" {
            b[8..12].fill(0);
        }
        b[offset] = 1;
        if key == "afdesign" {
            b[offset + 1] = 3;
        }
        assert_eq!(
            check(key, &b).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        b.fill(0);
    }
    let mut file = tempfile::tempfile().unwrap();
    put(&mut b, 16, b"TBOS");
    file.write_all(&b).unwrap();
    file.set_len(2 * ESTIMATE).unwrap();
    let c = Cancel::default();
    let v = View::new(&file, 0, 2 * ESTIMATE, &c).unwrap();
    for (key, limit) in [
        ("exs", 1 << 20),
        ("pzh", ESTIMATE),
        ("edb", ESTIMATE),
        ("fdb", ESTIMATE),
        ("qdf", ESTIMATE),
    ] {
        assert_eq!(probe(key, &v).unwrap().unwrap().size, limit);
    }
    let budget = std::sync::atomic::AtomicU64::new(0);
    assert!(probe("exs", &v.clone().with_probe_budget(&budget)).is_err());
    c.cancel();
    assert!(probe("exs", &v).is_err());
}

#[test]
fn xfs_metadata_and_superblock_geometry() {
    let mut b = [0; 8192];
    put(&mut b, 0, b"XFSB\0\0\x10\0");
    put(&mut b, 102, &[2, 0, 1, 0]);
    put(&mut b, 120, &[12, 9, 8]);
    accepts("xfs", &b, "xfs", 4096, Integrity::Structural);
    b[121] = 16;
    assert!(check("xfs", &b).unwrap().is_none());
    put(&mut b, 0, b"XAGF\0\0\0\x01");
    accepts("xfs", &b, "xfs", 512, Integrity::Estimated);
    put(&mut b, 0, b"IN\0\0\x02");
    accepts("xfs", &b, "xfs", 512, Integrity::Estimated);
    b[29] = 9;
    assert!(check("xfs", &b).unwrap().is_none());
}

#[test]
fn yamaha_unsorted_and_truncated() {
    let mut b = [0; 1024];
    put(&mut b, 6, b"PATTERN");
    put(&mut b, 16, b"Ver 01.00");
    put(&mut b, 48, b"YSFC\xff\xff\xff\xff");
    put(&mut b, 132, &768u32.to_be_bytes());
    put(&mut b, 140, &512u32.to_be_bytes());
    put(&mut b, 772, &100u32.to_be_bytes());
    accepts("x4a", &b, "x4p", 868, Integrity::Structural);
    assert_eq!(
        check("x4a", &b[..867]).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
    b[775] = 0;
    assert!(check("x4a", &b).unwrap().is_none());
}

#[test]
fn xm_multiple_sample_headers() {
    let mut b = [0; 1024];
    put(&mut b, 0, b"Extended Module: ");
    put(&mut b, 60, &276u32.to_le_bytes());
    put(&mut b, 70, &[1, 0, 1, 0]);
    put(&mut b, 336, &[9, 0, 0, 0, 0, 1, 0, 5, 0]);
    put(&mut b, 350, &263u32.to_le_bytes());
    put(&mut b, 377, &[2, 0, 40]);
    put(&mut b, 613, &[13]);
    put(&mut b, 653, &[24]);
    accepts("xm", &b, "xm", 730, Integrity::Structural);
    b[336] = 8;
    assert!(check("xm", &b).unwrap().is_none());
}

#[test]
fn jpeg_xr_planes_and_directory_loop() {
    let mut b = [0; 512];
    put(&mut b, 0, b"II\xbc\x01\x08\0\0\0\x04\0");
    for (i, value) in [128u32, 128, 256, 32].into_iter().enumerate() {
        let p = 10 + i * 12;
        put(&mut b, p, &[0xc0 + i as u8, 0xbc, 4, 0, 1]);
        put(&mut b, p + 8, &value.to_le_bytes());
    }
    accepts("wdp", &b, "wdp", 288, Integrity::Structural);
    b[58] = 8;
    assert!(check("wdp", &b).unwrap().is_none());
    b[58] = 0;
    b[46] = 0xcc;
    assert!(check("wdp", &b).unwrap().is_none());
}
