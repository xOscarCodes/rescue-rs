use super::*;
use crate::{Cancel, ImageSource};

struct Bytes<'a>(&'a [u8]);

impl ImageSource for Bytes<'_> {
    fn read_chunk(&self, offset: u64, dest: &mut [u8]) -> io::Result<usize> {
        let available = &self.0[offset as usize..];
        let n = dest.len().min(available.len());
        dest[..n].copy_from_slice(&available[..n]);
        Ok(n)
    }
}

fn run(key: &str, input: &[u8]) -> Probe {
    let sig = signatures()
        .into_iter()
        .find(|s| {
            s.key == key
                && input
                    .get(s.offset..)
                    .is_some_and(|bytes| bytes.starts_with(&s.magic))
        })
        .unwrap();
    probe(
        &sig,
        &View::new(&Bytes(input), 0, input.len() as u64, &Cancel::default())?,
    )
}

fn exact(key: &str, ext: &str, data: &[u8]) {
    let padded = [data, b"other bytes"].concat();
    let result = run(key, &padded).unwrap().unwrap();
    assert_eq!(result.size, data.len() as u64);
    assert_eq!(result.extension, ext);
    assert_eq!(
        result.integrity,
        if key == "png" {
            Integrity::Checksum
        } else {
            Integrity::Structural
        }
    );
}

#[test]
fn dispatch_is_precise_and_all_variants_stay_bounded() {
    let mut primary = crate::formats::signatures();
    primary.extend(crate::translated::signatures());
    primary.extend(crate::media::signatures());
    assert!(!primary.iter().any(handles));
    let all = signatures();
    for sig in &all {
        assert!(handles(sig));
        assert_eq!(
            all.iter()
                .filter(|s| s.key == sig.key && s.magic == sig.magic && sig.offset == s.offset)
                .count(),
            1
        );
        for fill in [0, 255] {
            let mut input = vec![fill; sig.offset];
            input.extend(&sig.magic);
            let min = input.len() as u64;
            input.resize(2304, fill);
            let bytes = Bytes(&input);
            let cancel = Cancel::default();
            for n in [min - 1, min, min + 1, 2304] {
                let view = View::new(&bytes, 0, n, &cancel).unwrap();
                match probe(sig, &view) {
                    Ok(Some(e)) => assert!((min..=n).contains(&e.size)),
                    Ok(None) => (),
                    Err(e) => assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof),
                }
            }
            let budget = std::sync::atomic::AtomicU64::new(0);
            let view = View::new(&bytes, 0, 2304, &cancel)
                .unwrap()
                .with_probe_budget(&budget);
            assert!(
                probe(sig, &view)
                    .unwrap_err()
                    .get_ref()
                    .unwrap()
                    .is::<crate::source::BudgetExceeded>()
            );
            input[sig.offset] ^= 1;
            let bytes = Bytes(&input);
            let view = View::new(&bytes, 0, 2304, &cancel).unwrap();
            assert!(probe(sig, &view).unwrap().is_none());
            cancel.cancel();
            assert!(probe(sig, &view).is_err());
        }
    }
}

#[test]
fn estimated_design_mail_and_accounting_variants() {
    let mut db = vec![0; 0x880];
    db[20..24].copy_from_slice(b"\x5e\xba\x7a\xda");
    assert!(run("qbb", &db).unwrap().is_none());
    db[0x87a..].copy_from_slice(b"Sybase");
    assert!(run("qbb", &db[..db.len() - 1]).unwrap().is_none());
    for (key, ext, header) in [
        ("qbb", "qbw", db.as_slice()),
        ("drw", "drw", b"\x01\xff\x02\x04\x03\x02\0\x02\x02\x02"),
        (
            "pst",
            "wab",
            b"\x9c\xcb\xcb\x8d\x13\x75\xd2\x11\x91\x58\0\xc0\x4f\x79\x56\xa4",
        ),
        ("mb", "mp", b"FOR4\0\0\0\x08MPLEFOR4"),
        ("dat", "dat", b"0~\0\0\0\0\0\0"),
    ] {
        let file = run(key, header).unwrap().unwrap();
        assert_eq!(file.extension, ext);
        assert_eq!(file.integrity, Integrity::Estimated);
        assert_eq!(file.size, header.len() as u64);
        let sig = signatures().into_iter().find(|s| s.key == key).unwrap();
        let big_view = probe(
            &sig,
            &View::new(&Bytes(header), 0, 64 << 20, &Cancel::default()).unwrap(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(big_view.size, if key == "dat" { 2 << 20 } else { 16 << 20 });
    }
    assert!(run("mb", b"BAD!\0\0\0\x08MPLEFOR4").unwrap().is_none());
    // Existing MAUI-based registration still validates the original trigger.
    let mut qbw = [0; 1024];
    qbw[4] = 0x56;
    qbw[96..100].copy_from_slice(b"MAUI");
    let file = crate::translated::probe(
        "qbb",
        &View::new(&Bytes(&qbw), 0, 1024, &Cancel::default()).unwrap(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        (file.extension.as_str(), file.size, file.integrity),
        ("qbw", 1024, Integrity::Structural)
    );
}

#[test]
fn history_requires_its_associated_record_at_both_offsets() {
    for offset in [4, 10] {
        let mut input = vec![0; offset + 56];
        input[offset..offset + 8].copy_from_slice(b"NFPKDDAT");
        assert!(run("dat", &input).unwrap().is_none());
        input[offset + 44..].copy_from_slice(b"BrowserVisit");
        let file = run("dat", &input).unwrap().unwrap();
        assert_eq!(file.integrity, Integrity::Estimated);
        assert_eq!(file.size, input.len() as u64);
        assert!(run("dat", &input[..input.len() - 1]).unwrap().is_none());
    }
}

#[test]
fn big_endian_after_effects_length() {
    exact("riff", "aep", b"RIFX\0\0\0\x0cEgg!LIST\0\0\0\0");
    assert!(run("riff", b"RIFX\0\0\0\x03Egg!").unwrap().is_none());
    assert!(run("riff", b"RIFX\0\0\0\x04WAVE").unwrap().is_none());
    assert_eq!(
        run("riff", b"RIFX\0\0\0\x0cEgg!").unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
}

#[test]
fn winzip_offsets_must_share_one_origin() {
    for prefix in [0u32, 4] {
        let mut local = [0; 30];
        local[..4].copy_from_slice(b"PK\x03\x04");
        local[4] = 20;
        local[14..18].copy_from_slice(&crc32fast::hash(b"abc").to_le_bytes());
        local[18] = 3;
        local[22] = 3;
        local[26] = 1;
        let mut bytes = b"PK00".to_vec();
        bytes.extend(local);
        bytes.extend(b"xabc");
        bytes.extend(b"PK\x01\x02\x14\0");
        bytes.extend(&local[4..]);
        bytes.extend([0; 10]);
        let offset = bytes.len();
        bytes.extend(prefix.to_le_bytes());
        bytes.extend(b"xPK\x05\x06\0\0\0\0\x01\0\x01\0");
        bytes.extend(47u32.to_le_bytes());
        bytes.extend((34 + prefix).to_le_bytes());
        bytes.extend([0; 2]);
        exact("zip", "zip", &bytes);
        bytes[offset] ^= 4;
        assert!(run("zip", &bytes).unwrap().is_none());
        bytes[offset] ^= 4;
        bytes[35] ^= 1;
        assert!(run("zip", &bytes).unwrap().is_none());
    }
}

fn chunk(data: &mut Vec<u8>, name: &[u8; 4], body: &[u8]) {
    data.extend((body.len() as u32).to_be_bytes());
    let start = data.len();
    data.extend(name);
    data.extend(body);
    data.extend(crc32fast::hash(&data[start..]).to_be_bytes());
}

#[test]
fn network_graphics_check_each_crc_and_stop_at_correct_terminator() {
    let mut jng = b"\x8bJNG\r\n\x1a\n".to_vec();
    chunk(
        &mut jng,
        b"JHDR",
        b"\0\0\0\x01\0\0\0\x01\x08\x08\x08\0\0\0\0\0",
    );
    chunk(&mut jng, b"JDAT", b"\xff\xd8\xff\xd9");
    chunk(&mut jng, b"IEND", b"");
    exact("png", "jng", &jng);
    let mut mng = b"\x8aMNG\r\n\x1a\n".to_vec();
    let mut mhdr = [0; 28];
    mhdr[3] = 1;
    mhdr[7] = 1;
    chunk(&mut mng, b"MHDR", &mhdr);
    mng.extend(&jng[8..]);
    chunk(&mut mng, b"MEND", b"");
    exact("png", "mng", &mng);
    for mut file in [jng, mng] {
        assert_eq!(
            run("png", &file[..file.len() - 1]).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        file[20] ^= 128;
        assert!(run("png", &file).unwrap().is_none());
    }
}

#[test]
fn plain_netpbm_dimensions_and_ranges() {
    exact("pnm", "pbm", b"P1\n# plain\n3 2\n011\n1 0 1\n");
    exact(
        "pnm",
        "pgm",
        b"P2\n# plain\n1 2\n65535\n12\n# green\n65535\r\n",
    );
    exact("pnm", "ppm", b"P3\n# plain\n1 1\n255\n0 128 255\n");
    for data in [
        b"P1\n# plain\n1 1\n11\n".as_slice(),
        b"P2\n# bad\n1 1\n256\n257\n",
        b"P3\n# bad\n1 1\n255\n0 1\n",
        b"P2\n# bad\n0 1\n1\n0\n",
    ] {
        assert!(run("pnm", data).unwrap().is_none());
    }
}

#[test]
fn quicktime_identifying_atoms_and_padding() {
    let moov = b"\0\0\0\x10moov\0\0\0\x08mvhd";
    let mdat = b"\0\0\0\x01mdat\0\0\0\0\0\0\0\x14data";
    for &(_, _, magic) in RULES.iter().filter(|r| r.0 == "mp4") {
        let mut data = match magic {
            b"jP  " => continue,
            b"moov" => moov.to_vec(),
            b"mdat" => mdat.to_vec(),
            b"pnot" => b"\0\0\0\x14pnot012345678901".to_vec(),
            _ => [b"\0\0\0\x08".as_slice(), magic].concat(),
        };
        if magic != b"moov" {
            data.extend(moov);
        }
        if magic != b"mdat" {
            data.extend(mdat);
        }
        exact("mp4", "mov", &data);
    }
    let data = [
        b"\0\0\0\x08free\0\0\0\x14ftypisom\0\0\0\0isom".as_slice(),
        moov,
        mdat,
    ]
    .concat();
    exact("mp4", "mp4", &data);
    for bad in [
        b"der.mdat\" anim=\"".as_slice(),
        b"\0\0\0\x08wide",
        b"\0\0\0\x07free",
        b"\0\0\0\x0cjP  abcd",
        b"\0\0\0\x08pnot",
        b"\0\0\0\x01moov\xff\xff\xff\xff\xff\xff\xff\xff",
    ] {
        assert!(run("mp4", bad).unwrap().is_none());
    }
    let jp2=b"\0\0\0\x0cjP  \r\n\x87\n\0\0\0\x14ftypjp2 \0\0\0\0jp2 \0\0\0\x1ejp2h\0\0\0\x16ihdr\0\0\0\x01\0\0\0\x01\0\x01\x07\x07\0\0\0\0\0\x0ejp2c\xff\x4f\xff\x51\xff\xd9";
    exact("mp4", "jp2", jp2);
}

#[test]
fn system_header_and_mpeg4_visual_sequence() {
    let mut program = *b"\0\0\x01\xbb\0\x06\x80\0\x01\0\x20\xff\0\0\x01\xe0\0\x03abc\0\0\x01\xb9";
    exact("mpg", "mpg", &program);
    program[6] = 0;
    assert!(run("mpg", &program).unwrap().is_none());
    let mut video = b"\0\0\x01\xb5\x89\x10\0\0\x01\x20abcd\0\0\x01\xb6xyz".to_vec();
    assert!(run("mpg", &video).unwrap().is_none());
    video.resize(16389, 255);
    video.extend(b"\0\0\x01\xb1");
    exact("mpg", "mpg", &video);
    video[4] = 0;
    assert!(run("mpg", &video).unwrap().is_none());
}

#[test]
fn five_packet_alignment_and_stream_identifiers() {
    for (prefix, tag, extension) in [
        (0, b"TSHV", "m2t"),
        (4, b"SDVS", "tod"),
        (4, b"HDPR", "m2ts"),
        (4, b"HDMV", "m2ts"),
    ] {
        let stride = 188 + prefix;
        let mut stream = vec![0; stride * 5];
        for packet in stream.chunks_exact_mut(stride) {
            packet[prefix..prefix + 4].copy_from_slice(&[0x47, 0x01, 0x10, 0x10]);
        }
        exact("ts", "ts", &stream);
        if prefix == 4 {
            stream[215..219].copy_from_slice(tag);
            stream[232..236].copy_from_slice(tag);
        } else {
            stream[395..399].copy_from_slice(tag);
        }
        exact("m2ts", extension, &stream);
        exact("ts", extension, &stream);
        stream[3 * stride + prefix] = 0;
        for key in ["ts", "m2ts"] {
            assert!(run(key, &stream).unwrap().is_none());
        }
    }
}

#[test]
fn single_page_ogg_requires_crc() {
    let mut stream = [0; 32];
    stream[..6].copy_from_slice(b"OggS\0\x06");
    stream[14] = 1;
    stream[22..26].copy_from_slice(&0x2e8b8340u32.to_le_bytes());
    stream[26..].copy_from_slice(b"\x01\x04data");
    let file = run("ogg", &stream).unwrap().unwrap();
    assert_eq!((file.size, file.integrity), (32, Integrity::Checksum));
    stream[31] ^= 1;
    assert!(run("ogg", &stream).unwrap().is_none());
}

#[test]
fn pcx_raw_rows_palette_and_legacy_rle() {
    let mut image = [0; 130];
    image[0] = 10;
    image[1] = 5;
    image[3] = 8;
    image[8] = 1;
    image[65] = 1;
    image[66] = 2;
    image[128..].copy_from_slice(&[0xc2, 10]);
    exact("pcx", "pcx", &image);
    let mut palette = image.to_vec();
    palette.push(12);
    palette.extend([1; 768]);
    exact("pcx", "pcx", &palette);
    image[2] = 1;
    for version in [0, 4] {
        image[1] = version;
        exact("pcx", "pcx", &image);
    }
    image[66] = 1;
    assert!(run("pcx", &image).unwrap().is_none());
    assert!(run("pcx", &image[..17]).unwrap().is_none());
}
