use super::*;
use crate::Cancel;
use std::io::Write;

fn check(key: &str, b: &[u8]) -> End {
    let mut f = tempfile::tempfile()?;
    f.write_all(b"prefix")?;
    f.write_all(b)?;
    boundary(key, &View::new(&f, 6, b.len() as u64, &Cancel::default())?)
}

fn verify(key: &str, b: &[u8]) {
    let mut full = b.to_vec();
    full.extend([0x55; 4096]);
    assert_eq!(check(key, &full).unwrap(), Some(b.len() as u64), "{key}");
    assert_eq!(check(key, b).unwrap(), Some(b.len() as u64), "{key}");
    match check(key, &b[..b.len() - 1]) {
        Ok(None) => (),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => (),
        other => panic!("unexpected truncated result for {key}: {other:?}"),
    }
}
fn be(b: &mut [u8], at: usize, n: u32) {
    b[at..at + 4].copy_from_slice(&n.to_be_bytes());
}
fn le(b: &mut [u8], at: usize, n: u32) {
    b[at..at + 4].copy_from_slice(&n.to_le_bytes());
}

#[test]
fn rhino_cross_checks_eof_size() {
    let mut b = b"3D Geometry File Format        4".to_vec();
    b.resize(64, 0);
    le(&mut b, 32, 1);
    le(&mut b, 36, 4);
    le(&mut b, 44, 0x10000010);
    le(&mut b, 52, 0x7fff);
    le(&mut b, 56, 4);
    le(&mut b, 60, 64);
    verify("3dm", &b);
    b[60] = 65;
    assert_eq!(check("3dm", &b).unwrap(), None);
}

#[test]
fn lotus_follows_record_lengths() {
    let mut b = vec![
        0, 0, 2, 0, 4, 4, 6, 0, 8, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0,
    ];
    verify("wks", &b);
    b[20] = 1;
    assert_eq!(check("wks", &b).unwrap(), None);
}

#[test]
fn adobe_records() {
    let mut b = b"8BCB\0\x01\x0b\0".to_vec();
    b.resize(45, 0);
    b[25] = 1;
    verify("acb", &b);
    b.extend(b"spflspot");
    assert_eq!(check("acb", &b).unwrap(), Some(53));
    b[31] = 9;
    assert_eq!(check("acb", &b).unwrap(), None);

    let mut b = b"cush\0\0\0\x02".to_vec();
    b.resize(72, 0);
    be(&mut b, 8, 1);
    be(&mut b, 12, 1);
    be(&mut b, 20, 1);
    be(&mut b, 24, 44);
    b[28] = 1;
    verify("csh", &b);
    b[23] = 0;
    assert_eq!(check("csh", &b).unwrap(), None);

    let mut b = b"\0\x028BSL\0\x03".to_vec();
    b.resize(60, 0);
    be(&mut b, 12, 1);
    be(&mut b, 16, 40);
    be(&mut b, 20, 16);
    be(&mut b, 40, 16);
    verify("asl", &b);
    b[23] = 0;
    assert_eq!(check("asl", &b).unwrap(), None);
}

#[test]
fn dvi_links_preamble_page_and_postamble() {
    let mut b = vec![247, 2, 1, 131, 146, 192, 28, 59, 0, 0, 0, 0, 3, 232, 0, 139];
    b.resize(60, 0);
    be(&mut b, 56, u32::MAX);
    b.extend([239, 10, 249, 0, 0, 0, 15, 2, 223, 223, 223, 223, 140]);
    let post = b.len();
    b.push(248);
    b.extend(15u32.to_be_bytes());
    b.extend_from_within(2..14);
    b.resize(post + 29, 0);
    b[post + 28] = 1;
    b.push(249);
    b.extend((post as u32).to_be_bytes());
    b.extend([2, 223, 223, 223, 223]);
    b.resize(b.len().next_multiple_of(4), 223);
    verify("dvi", &b);
    b[post + 33] ^= 1;
    assert_eq!(check("dvi", &b).unwrap(), None);
}

#[test]
fn bdb_checks_last_page() {
    let mut b = vec![0; 1024];
    le(&mut b, 12, 0x061561);
    le(&mut b, 16, 9);
    le(&mut b, 20, 512);
    b[25] = 8;
    le(&mut b, 32, 1);
    le(&mut b, 520, 1);
    verify("db", &b);
    b[520] = 0;
    assert_eq!(check("db", &b).unwrap(), None);
}

#[test]
fn finder_allocation_map() {
    let mut b = vec![0; 8196];
    b[..8].copy_from_slice(b"\0\0\0\x01Bud1");
    for at in [8, 12, 16] {
        be(&mut b, at, 2048);
    }
    be(&mut b, 2052, 3);
    be(&mut b, 2060, 2048 | 11);
    be(&mut b, 2064, 32 | 5);
    be(&mut b, 2068, 4096 | 12);
    be(&mut b, 36, 2);
    b[3084..3097].copy_from_slice(b"\0\0\0\x01\x04DSDB\0\0\0\x01");
    verify("dsstore", &b);
    be(&mut b, 2068, 2048 | 11);
    assert_eq!(check("dsstore", &b).unwrap(), None);
}

#[test]
fn stata_labels() {
    let mut b = vec![0; 318];
    b[..6].copy_from_slice(&[114, 2, 1, 0, 1, 0]);
    le(&mut b, 6, 3);
    b[109] = 251;
    b[110] = b'x';
    b[147] = b'%';
    verify("dta", &b);
    b[196] = b'l';
    b.resize(376, 0);
    le(&mut b, 318, 18);
    b[322] = b'l';
    le(&mut b, 358, 1);
    le(&mut b, 362, 2);
    b[374] = b'a';
    verify("dta", &b);
    b[322] = b'x';
    assert_eq!(check("dta", &b).unwrap(), None);
    b[196] = 0;
    verify("dta", &b);
}

#[test]
fn spss_declared_cells_and_compression() {
    let mut b = vec![0; 224];
    b[..4].copy_from_slice(b"$FL2");
    le(&mut b, 64, 2);
    le(&mut b, 68, 1);
    le(&mut b, 80, 1);
    le(&mut b, 176, 2);
    le(&mut b, 208, 999);
    verify("sav", &b);
    le(&mut b, 72, 1);
    b[216..218].copy_from_slice(&[101, 252]);
    verify("sav", &b);
    b[216] = 252;
    assert_eq!(check("sav", &b).unwrap(), None);
}

#[test]
fn tz_two_blocks_and_footer() {
    let mut b = vec![0; 54];
    b[..4].copy_from_slice(b"TZif");
    be(&mut b, 36, 1);
    be(&mut b, 40, 4);
    b[50..53].copy_from_slice(b"UTC");
    verify("tz", &b);
    b[4] = b'2';
    b.extend_from_within(..);
    b.extend(b"\nUTC0\n");
    verify("tz", &b);
    b[108] = 0;
    assert_eq!(check("tz", &b).unwrap(), None);
}

#[test]
fn dicom_requires_terminal_evidence() {
    let mut b = vec![0; 128];
    b.extend(b"DICM\x02\0\0\0UL\x04\0\x1c\0\0\0");
    b.extend(b"\x02\0\x10\0UI\x14\x001.2.840.10008.1.2.1\0");
    b.extend(b"\xe0\x7f\x10\0OB\0\0\x02\0\0\0xx");
    let mut naked = b.clone();
    naked.extend([0; 12]);
    assert_eq!(check("dcm", &naked).unwrap(), None);
    b.extend(b"\xfc\xff\xfc\xffOB\0\0\x02\0\0\0\0\0");
    verify("dcm", &b);
    b.truncate(172);
    b.extend(b"\x08\0\x01\0UL\x04\0\x0a\0\0\0");
    b.extend(b"\x08\0\x08\0CS\x02\0AB");
    verify("dcm", &b);
    b[180] = 9;
    assert_eq!(check("dcm", &b).unwrap(), None);
}

#[test]
fn io_failure_is_not_a_format_mismatch() {
    let f = tempfile::tempfile().unwrap();
    let cancel = Cancel::default();
    cancel.cancel();
    let v = View::new(&f, 0, 512, &cancel).unwrap();
    assert_eq!(
        boundary("wks", &v).unwrap_err().kind(),
        io::ErrorKind::Other
    );
}
