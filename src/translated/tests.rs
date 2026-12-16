use super::*;
use std::io::Write;

fn check(key: &str, bytes: &[u8]) -> io::Result<Option<Extent>> {
    let mut file = tempfile::tempfile()?;
    file.write_all(bytes)?;
    let cancel = crate::Cancel::default();
    probe(key, &View::new(&file, 0, bytes.len() as u64, &cancel)?)
}

#[test]
fn bpg_rejects_reserved_colors_and_nonzero_grayscale_color_space() -> io::Result<()> {
    let mut bytes = *b"BPG\xfb\x53\x40\x20\x10\x04data";
    for (format, color, accepted) in [
        (0x53, 0x40, true),
        (0x53, 0x50, false),
        (0x00, 0x10, false),
        (0x00, 0x00, true),
    ] {
        bytes[4] = format;
        bytes[5] = color;
        assert_eq!(check("bpg", &bytes)?.is_some(), accepted);
    }
    // The noise benchmark hit this header. Reject it before trusting its length.
    let noise = b"BPG\xfb\x53\x9f\x42\xbc\x6c\xf1\xb4\x75\x20";
    assert!(check("bpg", noise)?.is_none());
    Ok(())
}

#[test]
fn all_registrations_reject_missing_bytes_or_stay_in_bounds() -> io::Result<()> {
    for rule in RULES {
        assert!(!rule.magic.is_empty() && rule.magic.len() <= 256);
        assert!(rule.max > 0 && !rule.description.is_empty(), "{}", rule.key);
        if let Boundary::Footer(tails) = rule.boundary {
            assert!(!tails.is_empty() && tails.iter().all(|(m, _)| !m.is_empty()));
        }
        for fill in [0, 255, 127] {
            let mut bytes = vec![fill; rule.offset];
            bytes.extend(rule.magic);
            let min = bytes.len();
            bytes.resize(min + 512, fill);
            for n in [min - 1, min, min + 1, bytes.len()] {
                match check(rule.key, &bytes[..n]) {
                    Ok(Some(e)) => {
                        assert!((min as u64..=n as u64).contains(&e.size));
                        assert_eq!(e.integrity, Integrity::Structural);
                    }
                    Ok(None) => (),
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => (),
                    Err(e) => return Err(e),
                }
            }
        }
    }
    Ok(())
}

#[test]
fn footer_markers_and_trailing_offsets_match_the_generated_tables() -> io::Result<()> {
    for r in RULES {
        let Boundary::Footer(tails) = r.boundary else {
            continue;
        };
        for &(tail, extra) in tails {
            let mut b = vec![0; 256];
            b[r.offset..r.offset + r.magic.len()].copy_from_slice(r.magic);
            match r.key {
                "als" => b[11..24].copy_from_slice(b"\x0cLiveDocument"),
                "arj" => {
                    b[2] = 30;
                    b[10] = 2;
                    let crc = crc32fast::hash(&b[4..34]);
                    b[34..38].copy_from_slice(&crc.to_le_bytes());
                }
                "asm" | "frm" | "drw" | "tph" => b[r.magic.len()..r.magic.len() + 4].fill(b'A'),
                "bkf" => b[8] = 52,
                "cwk" => b[21] = 1,
                "e01" => b[9] = 1,
                "gp5" => b[21..23].copy_from_slice(b"5."),
                "njx" => b[6..12].copy_from_slice(b"NJStar"),
                "tivo" => b[28..34].copy_from_slice(b"<?xml "),
                "wee" => b[26..37].copy_from_slice(b"\nonMetaData"),
                "rar" if r.magic.len() == 7 => {
                    b[9] = 0x73;
                    b[12] = 13;
                    let crc = crc32fast::hash(&b[9..20]) as u16;
                    b[7..9].copy_from_slice(&crc.to_le_bytes());
                }
                "rar" => {
                    b[12..16].copy_from_slice(&[3, 1, 0, 0]);
                    let crc = crc32fast::hash(&b[12..16]);
                    b[8..12].copy_from_slice(&crc.to_le_bytes());
                }
                "xz" => continue, // independently encoded stream in tests/translated.rs
                _ => {}
            }
            b.extend(tail);
            b.resize(b.len() + extra as usize, b'\n');
            let expected = b.len() as u64;
            b.extend(b"trailing bytes");
            assert_eq!(
                check(r.key, &b)?.map(|e| e.size),
                Some(expected),
                "{}",
                r.key
            );
        }
    }
    Ok(())
}

#[test]
fn generated_fixed_sizes_and_nonzero_offset_anchors() -> io::Result<()> {
    for r in RULES {
        let Boundary::Fixed(n) = r.boundary else {
            continue;
        };
        let mut b = vec![0; n as usize + 4];
        b[r.offset..r.offset + r.magic.len()].copy_from_slice(r.magic);
        assert_eq!(check(r.key, &b)?.unwrap().size, n);
        assert_eq!(
            check(r.key, &b[..n as usize - 1]).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }
    Ok(())
}

#[test]
fn abr_requires_contiguous_records_to_byte_500() -> io::Result<()> {
    fn brush(lengths: &[u32]) -> Vec<u8> {
        let mut b = vec![0, 6, 0, 2];
        for &n in lengths {
            b.extend(b"8BIMsamp");
            b.extend(n.to_be_bytes());
            b.resize(b.len() + n as usize, 0);
        }
        b
    }
    // Registration #6 previously recognized a 16-byte file in this probe.
    let mut magic = brush(&[0]);
    magic[..2].fill(0);
    magic.resize(65536, 0);
    assert!(check("abr", &magic)?.is_none());

    for (lengths, end) in [
        (&[483][..], None),
        (&[484], Some(500)),
        (&[24, 447], None),
        (&[24, 448], Some(500)),
        (&[484, 7], Some(519)),
    ] {
        let mut b = brush(lengths);
        assert_eq!(check("abr", &b)?.map(|e| e.size), end);
        b.extend([0; 512]);
        assert_eq!(check("abr", &b)?.map(|e| e.size), end);
    }
    let mut gap = brush(&[24, 448]);
    gap[40] = b'X';
    assert!(check("abr", &gap)?.is_none());
    let mut cut = brush(&[484]);
    cut.pop();
    assert_eq!(
        check("abr", &cut).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
    Ok(())
}

#[test]
fn pcap_length_order_depends_on_format_version() -> io::Result<()> {
    for (major, minor, old, accepted) in [
        (1, 0, true, true),
        (2, 2, true, true),
        (2, 3, true, true),
        (2, 3, false, true),
        (2, 4, false, true),
        (2, 4, true, false),
    ] {
        let mut bytes = vec![0xd4, 0xc3, 0xb2, 0xa1, major, 0, minor, 0];
        bytes.extend([0; 8]);
        for field in [32u32, 1, 1577836800, 123456] {
            bytes.extend(field.to_le_bytes());
        }
        for field in if old { [60u32, 32] } else { [32, 60] } {
            bytes.extend(field.to_le_bytes());
        }
        bytes.extend([0; 128]);
        assert_eq!(
            check("pcap", &bytes)?.map(|e| e.size),
            accepted.then_some(72)
        );
        bytes[16] = 31;
        assert!(check("pcap", &bytes)?.is_none());
    }
    Ok(())
}
