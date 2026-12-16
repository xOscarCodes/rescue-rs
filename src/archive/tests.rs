use super::*;
use std::io::Write;

fn inspect(key: &str, b: &[u8]) -> io::Result<Option<Extent>> {
    let mut f = tempfile::tempfile()?;
    f.write_all(b"prefix")?;
    f.write_all(b)?;
    probe(
        key,
        &View::new(&f, 6, b.len() as u64, &crate::Cancel::default())?,
    )
}
fn exact_as(key: &str, ext: &str, b: &[u8]) {
    let padded = [b, &[0; 64]].concat();
    for image in [b, &padded] {
        let e = inspect(key, image)
            .unwrap()
            .unwrap_or_else(|| panic!("{key} rejected"));
        assert_eq!(e.integrity, Integrity::Structural);
        assert_eq!(e.extension, ext);
        assert_eq!(e.size, b.len() as u64, "{key}");
    }
}
fn exact(key: &str, b: &[u8]) {
    exact_as(key, key, b);
}
fn rejected(key: &str, b: &[u8]) {
    assert!(inspect(key, b).unwrap().is_none(), "{key}");
}
fn estimated(key: &str, b: &[u8]) {
    let e = inspect(key, b).unwrap().unwrap();
    assert_eq!(e.integrity, Integrity::Estimated);
    assert_eq!(e.size, b.len() as u64);
}
fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn ace_headers_and_crc() {
    let mut a = vec![0; 30];
    a[2] = 26;
    a[7..14].copy_from_slice(b"**ACE**");
    let crc = !crc32fast::hash(&a[4..]) as u16;
    a[..2].copy_from_slice(&crc.to_le_bytes());
    let file = [1, 1, 0, 3, 0, 0, 0];
    a.extend_from_slice(&(!crc32fast::hash(&file) as u16).to_le_bytes());
    a.extend_from_slice(&[7, 0]);
    a.extend_from_slice(&file);
    a.extend_from_slice(b"abc");
    exact("ace", &a);
    a[30] ^= 1;
    rejected("ace", &a);
}
#[test]
fn axcrypt_sections_and_bacula_blocks() {
    let mut a = hex("c0b9072e4f93f146a015792ca1d9e8211500000002");
    a.resize(37, 0);
    a.extend_from_slice(&[5, 0, 0, 0, 3, 13, 0, 0, 0, 63]);
    a.extend_from_slice(&16u64.to_le_bytes());
    a.extend_from_slice(&[0; 16]);
    exact("axx", &a);
    a[37] = 4;
    rejected("axx", &a);
    let mut b = [0; 64];
    for i in 0..2 {
        let h = &mut b[32 * i..];
        h[7] = 32;
        h[11] = i as u8;
        h[12..16].copy_from_slice(b"BB02");
    }
    exact("bac", &b);
    b[7] = 12;
    rejected("bac", &b);
}
#[test]
fn real_bzip_block_markers_and_lzip_trailer() {
    // bzip2 -1 applied to "abc" repeated 40,000 times (two blocks).
    let mut bz = hex(
        "425a68313141592653595a0b37e400411701003800200030cc0529a6aa4207552103552103cc50564994d670f8c8ec80034200400e0008000c33014a69a104ba104b420978bb9229c28483bfaa63d0",
    );
    exact("bz2", &bz);
    bz[11] ^= 1;
    rejected("bz2", &bz);
    let mut lz = b"LZIP\x01\x0c".to_vec();
    lz.extend_from_slice(&hex("00341949ee8e6821ffffffb9e00000"));
    lz.extend_from_slice(&crc32fast::hash(b"hello").to_le_bytes());
    lz.extend_from_slice(&5u64.to_le_bytes());
    lz.extend_from_slice(&41u64.to_le_bytes());
    exact("lz", &lz);
    lz[5] = 2;
    rejected("lz", &lz);
}
#[test]
fn lha_and_lzop() {
    let mut lha = [0; 29];
    lha[0] = 23;
    lha[2..7].copy_from_slice(b"-lh0-");
    lha[7] = 3;
    lha[11] = 3;
    lha[21] = 1;
    lha[22] = b'a';
    lha[1] = lha[2..25].iter().fold(0u8, |a, b| a.wrapping_add(*b));
    lha[25..28].copy_from_slice(b"abc");
    exact("lzh", &lha);
    lha[1] ^= 1;
    rejected("lzh", &lha);
    let mut lzo = hex("894c5a4f000d0a1a0a104020a00940010300001000");
    lzo.resize(34, 0);
    lzo.extend_from_slice(&crc32fast::hash(&lzo[9..]).to_be_bytes());
    lzo.extend_from_slice(b"\0\0\0\x03\0\0\0\x03abc\0\0\0\0");
    exact("lzo", &lzo);
    lzo[34] ^= 1;
    rejected("lzo", &lzo);
}
#[test]
fn gpg_packets_and_partial_body_lengths() {
    let session = [0x8c, 4, 4, 9, 0, 8];
    let mut gpg = session.to_vec();
    gpg.extend_from_slice(&[0xd2, 0xe9, 1]);
    gpg.extend_from_slice(&[0; 511]);
    gpg.extend_from_slice(&[3, 2, 2, 2]);
    exact("gpg", &gpg);
    let marked = [&b"\xa8\x03PGP"[..], &gpg].concat();
    exact_as("gpg", "pgp", &marked);
    gpg[8] = 5;
    rejected("gpg", &gpg);
    let mut key = hex("990006040000000001b401618806041301080000b00101");
    exact("gpg", &key);
    key[3] = 0;
    rejected("gpg", &key);
    let mut rsa = hex("85000d03000000000000000001000880a403616263");
    exact("gpg", &rsa);
    rsa[13] = 255;
    rejected("gpg", &rsa);
    estimated("gpg", &[session.as_slice(), b"\xa7xyz"].concat());
}
#[test]
fn mz_sections_and_certificate() {
    let mut e = vec![0; 1040];
    e[..2].copy_from_slice(b"MZ");
    e[60] = 64;
    e[64..66].copy_from_slice(b"PE");
    e[70] = 1;
    e[84] = 224;
    e[87] = 0x20;
    let opt = &mut e[88..];
    opt[0..2].copy_from_slice(&0x10bu16.to_le_bytes());
    opt[92] = 16;
    opt[129] = 4;
    opt[132] = 16;
    opt[224 + 17] = 2;
    opt[224 + 21] = 2;
    exact_as("exe", "dll", &e);
    e[86] = 2;
    e[87] = 0;
    exact("exe", &e);
    e[86] = 0;
    rejected("exe", &e);
    e[64] = b'N';
    estimated("exe", &e);
    for i in 0..64 {
        rejected("exe", &e[..i]);
    }
    for tag in [0x85, 0x8c, 0x95, 0x99] {
        rejected("gpg", &[tag, 255, 255]);
    }
}
#[test]
fn java_tables() {
    // Empty class X extending java/lang/Object.
    let mut c = hex(
        "cafebabe000000340005010001580700010100106a6176612f6c616e672f4f626a6563740700030021000200040000000000000000",
    );
    exact("class", &c);
    c[10] = 2;
    rejected("class", &c);
    let mut k =
        hex("feedfeed00000002000000010000000200016100000000000000000005582e353039000000023000");
    k.extend_from_slice(&[0; 20]);
    exact("jks", &k);
    k[11] = 0;
    rejected("jks", &k);
}
#[test]
fn bencoded_and_binary_metadata() {
    exact("torrent", b"d8:announce3:abc4:infod4:name1:x6:lengthi4eee");
    rejected("torrent", b"d8:announce3:abc1:xi-0ee");
    rejected("torrent", b"d8:announce18446744073709551616:a");
    let mut lz = b"mozLz40\0\x0d\0\0\0\x40abcd\x04\0\x50!!!!!".to_vec();
    exact("jsonlz4", &lz);
    lz[17] = 5;
    rejected("jsonlz4", &lz);
    let mut p = b"bplist00\x51X\x08".to_vec();
    p.extend_from_slice(&[0, 0, 0, 0, 0, 0, 1, 1]);
    p.extend_from_slice(&1u64.to_be_bytes());
    p.extend_from_slice(&0u64.to_be_bytes());
    p.extend_from_slice(&10u64.to_be_bytes());
    exact("plist", &p);
    p[10] = 33;
    rejected("plist", &p);
}
#[test]
fn rpm_signature_size() {
    let mut rpm = [0; 167];
    rpm[..5].copy_from_slice(b"\xed\xab\xee\xdb\x03");
    rpm[10] = b'X';
    rpm[79] = 5;
    for i in [96, 136] {
        rpm[i..i + 4].copy_from_slice(b"\x8e\xad\xe8\x01");
    }
    rpm[107] = 1;
    rpm[111] = 4;
    rpm[112..116].copy_from_slice(&1000u32.to_be_bytes());
    rpm[119] = 4;
    rpm[127] = 1;
    rpm[131] = 31;
    exact("rpm", &rpm);
    rpm[131] = 2;
    rejected("rpm", &rpm);
    rpm[79] = 0;
    estimated("rpm", &rpm);
}
#[test]
fn header_estimates() {
    let mut bfa = hex("2408199223001501");
    bfa.resize(42, 0);
    bfa[8] = 7;
    estimated("bfa", &bfa);
    bfa[15] = 255;
    rejected("bfa", &bfa);
    let mut xar = [0; 48];
    xar[..4].copy_from_slice(b"xar!");
    xar[5] = 28;
    xar[7] = 1;
    xar[15] = 20;
    estimated("xar", &xar);
    xar[27] = 3;
    rejected("xar", &xar);
    let mut prc = [0; 80];
    prc[60..64].copy_from_slice(b"appl");
    estimated("prc", &prc);
    prc[68] = 1;
    rejected("prc", &prc);
    estimated("pyc", b"\x03\xf3\r\n\0\0\0\0c\0\0\0");
    rejected("pyc", b"\x03\xf3\r\n\0\0\0\0c\0\0\x01");
}

#[test]
fn io_errors_partial_and_limits() {
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(b"d8:announce4:test").unwrap();
    let cancel = crate::Cancel::default();
    let view = View::new(&file, 0, 17, &cancel).unwrap();
    assert_eq!(
        probe("torrent", &view).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
    let budget = std::sync::atomic::AtomicU64::new(1);
    assert!(
        probe("torrent", &view.clone().with_probe_budget(&budget))
            .unwrap_err()
            .to_string()
            .contains("budget")
    );
    cancel.cancel();
    assert!(
        probe("torrent", &view)
            .unwrap_err()
            .to_string()
            .contains("cancel")
    );
    let data = [b"d8:announce1:x1:y".as_slice(), &[b'l'; 70]].concat();
    rejected("torrent", &data);
}

#[test]
fn lzip_members_have_independent_size_fields() {
    // Two real LZMA1 streams of "hello", including the lzip v1 trailer.
    let member =
        hex("4c5a4950010c00341949ee8e6821ffffffb9e0000086a6103605000000000000002900000000000000");
    let mut archive = member.repeat(2);
    exact("lz", &archive);
    for i in [5, 6, 33] {
        archive[member.len() + i] ^= 8;
        assert_eq!(
            inspect("lz", &archive).unwrap().unwrap().size,
            member.len() as u64
        );
        archive[member.len() + i] ^= 8;
    }
}
