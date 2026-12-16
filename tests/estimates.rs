use rescue::{Cancel, Event, Options, run};
use std::io::{self, Write};

#[test]
fn padding_before_a_real_file_is_not_a_dovecot_message() -> io::Result<()> {
    let mut file = tempfile::NamedTempFile::new()?;
    file.write_all(&vec![0; 81920])?;
    file.write_all(b"P1\n# plain\n3 2\n011\n1 0 1\n")?;
    for selected in [vec!["dovecot", "pnm"], vec!["dovecot"]] {
        let opts = Options {
            extended: true,
            formats: selected.iter().map(|k| k.to_string()).collect(),
            ..Options::default()
        };
        let mut matches = vec![];
        let stats = run(file.path(), None, &opts, &Cancel::default(), |e| {
            if let Event::Found(f) = e {
                matches.push(f.extension)
            }
        })?;
        assert_eq!(stats.files + stats.rejected, stats.candidates);
        assert_eq!(
            matches,
            vec![if selected.len() == 1 {
                "dovecot"
            } else {
                "pbm"
            }]
        );
    }
    Ok(())
}

fn shortened(
    key: &str,
    prefix: &[u8],
    split: usize,
    suffix: &[u8],
) -> io::Result<Vec<rescue::Finding>> {
    let mut image = tempfile::NamedTempFile::new()?;
    let mut bytes = prefix.to_vec();
    bytes.resize(split, 0);
    bytes.extend_from_slice(suffix);
    bytes.resize(12 << 10, 0);
    image.write_all(&bytes)?;
    let mut sig = tempfile::NamedTempFile::new()?;
    writeln!(sig, "stop 0 \"NEXTHEADER\"")?;
    writeln!(sig, "stop 0 0x9883,\"END\"")?;
    let mut hits = vec![];
    let options = Options {
        extended: true,
        formats: vec![key.into(), "stop".into()],
        signature_file: Some(sig.path().to_owned()),
        chunk_size: 1024,
        ..Options::default()
    };
    let stats = run(image.path(), None, &options, &Cancel::default(), |event| {
        if let Event::Found(f) = event {
            hits.push(f);
        }
    })?;
    assert_eq!(stats.files + stats.rejected, stats.candidates);
    let next = hits.pop().unwrap();
    assert_eq!(next.extension, "stop");
    assert_eq!(next.offset, split as u64);
    Ok(hits)
}

#[test]
fn minimums_and_page_rounding_survive_a_later_header() -> io::Result<()> {
    let mut bfa = b"\x24\x08\x19\x92\x23\0\x15\x01".to_vec();
    bfa.extend(600u64.to_le_bytes());
    let mut fh = b"AGD1\xbe\xb8\xbb\xce".to_vec();
    fh.extend(4300u32.to_be_bytes());
    let mut fp = b"\x00\x01\x00\x00\x00\x02\x00\x01\x00\x05\x00\x02\x00\x02\xc0HBAM7".to_vec();
    fp.resize(0x20d, 0);
    fp.extend(b"HBAM");
    fp.resize(0x21e, 0);
    fp.extend(b"Pro 12");
    let mut enc = 4096u64.to_be_bytes().to_vec();
    enc.extend([0; 4]);
    enc.extend(0x3c81b7f5u32.to_be_bytes());
    for (key, bytes, minimum) in [
        ("bfa", bfa, 635),
        ("fh5", fh, 4300),
        ("fp7", fp.clone(), 4096),
        ("ecryptfs", enc, 4096),
    ] {
        assert!(
            shortened(key, &bytes, minimum - 1, b"NEXTHEADER")?.is_empty(),
            "{key}"
        );
        let kept = shortened(key, &bytes, minimum, b"NEXTHEADER")?;
        assert_eq!(kept.len(), 1, "{key}");
        assert_eq!(kept[0].size, minimum as u64);
        assert_eq!(kept[0].integrity, rescue::Integrity::Estimated);
    }
    let kept = shortened("fp7", &fp, 6500, b"NEXTHEADER")?;
    assert_eq!(kept[0].extension, "fmp12");
    assert_eq!(kept[0].size, 4096);
    Ok(())
}

#[test]
fn shortened_text_must_preserve_its_match_and_complete_utf8() -> io::Result<()> {
    let snz = b"DEFAULT\nabc";
    assert!(shortened("snz", snz, snz.len(), b"NEXTHEADER.snz\n")?.is_empty());
    let win = b"\xef\xbb\xbfOpera Preferences version 2.1\nitem=\xe2";
    let kept = shortened("win", win, win.len(), b"\x98\x83END")?;
    assert_eq!(kept[0].size, win.len() as u64 - 1);
    Ok(())
}

#[test]
fn quark_project_keeps_both_leading_bytes_and_the_endian_tag() -> io::Result<()> {
    for marker in [b"IIXPR3", b"MMXPR3"] {
        // file_qxd.c header_check_qxp accepts this full eight-byte header.
        // XPR3 at offset four is its suffix, not a second document.
        let mut bytes = vec![0x7b; 1022];
        bytes.extend([0, 0]);
        bytes.extend(marker);
        bytes.resize(1086, 0);
        bytes.extend(b"XPR3standalone");
        let hits = shortened("qxd", &bytes, 1200, b"NEXTHEADER")?;
        assert_eq!(hits.len(), 2);
        assert_eq!(
            (hits[0].offset, hits[0].size, hits[0].extension.as_str()),
            (1022, 64, "qxp")
        );
        assert_eq!(
            (hits[1].offset, hits[1].size, hits[1].extension.as_str()),
            (1086, 114, "qxd")
        );
        assert!(
            hits.iter()
                .all(|f| f.integrity == rescue::Integrity::Estimated)
        );
    }
    Ok(())
}
