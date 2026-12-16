use super::*;
use crate::Cancel;
use std::io::Write;

fn test_probe(key: &str, data: &[u8]) -> Probe {
    let mut f = tempfile::tempfile()?;
    f.write_all(data)?;
    let cancel = Cancel::default();
    let view = View::new(&f, 0, data.len() as u64, &cancel)?;
    probe(key, &view)
}

fn exact(key: &str, ext: &str, data: &[u8]) {
    assert!(
        signatures()
            .iter()
            .any(|s| s.key == key && data[s.offset..].starts_with(&s.magic))
    );
    let mut padded = data.to_vec();
    padded.extend_from_slice(b"unrelated bytes");
    let extent = test_probe(key, &padded).unwrap().unwrap();
    assert_eq!(extent.extension, ext);
    assert_eq!(extent.size, data.len() as u64);
    assert_eq!(
        extent.integrity,
        if matches!(key, "png" | "gz") {
            Integrity::Checksum
        } else {
            Integrity::Structural
        }
    );
    assert_eq!(
        test_probe(key, &data[..data.len() - 1]).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
}

#[test]
fn jpeg_skips_thumbnail_and_stuffed_bytes() {
    let data=b"\xff\xd8\xff\xe1\0\x06\xff\xd8\xff\xd9\xff\xc2\0\x0b\x08\0\x01\0\x01\x01\x01\x11\0\xff\xda\0\x08\x01\x01\0\0\x3f\0\x32\xff\0\xd9\xff\xd0\x12\xff\xd9";
    exact("jpg", "jpg", data);
    let header = &data[..33]; // through the SOS header
    for tail in [b"\xff\xd9".as_slice(), b"\xff\xd0\xff\xd9"] {
        assert!(
            test_probe("jpg", &[header, tail].concat())
                .unwrap()
                .is_none()
        );
    }
    exact("jpg", "jpg", &[header, b"\xff\0\xff\xd9"].concat());
    // A valid first scan must not mask an empty second scan.
    let second = [&data[..data.len() - 2], &header[23..], b"\xff\xd9"].concat();
    assert!(test_probe("jpg", &second).unwrap().is_none());
    assert!(test_probe("jpg", b"\xff\xd8\xff\xd9").unwrap().is_none());
}

#[test]
fn gif_comment_with_fake_trailer() {
    let data=b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff!\xfe\x01;\0,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";
    exact("gif", "gif", data);
}

#[test]
fn png_crc_and_data() {
    let mut data = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, bytes) in [
        (b"IHDR", b"\0\0\0\x01\0\0\0\x01\x08\0\0\0\0".as_slice()),
        (b"IDAT", b"\x78\x9c\x63\x60\0\0\0\x02\0\x01"),
        (b"IEND", b""),
    ] {
        data.extend((bytes.len() as u32).to_be_bytes());
        let start = data.len();
        data.extend(kind);
        data.extend(bytes);
        data.extend(crc32fast::hash(&data[start..]).to_be_bytes());
    }
    exact("png", "png", &data);
    data[41] ^= 1;
    assert!(test_probe("png", &data).unwrap().is_none());
}

#[test]
fn gzip_fields_and_bad_crc() {
    let mut z = flate2::GzBuilder::new()
        .filename("photo")
        .comment("test")
        .extra(vec![1, 2])
        .write(Vec::new(), flate2::Compression::default());
    z.write_all(&vec![42; 128 * 1024]).unwrap();
    let mut data = z.finish().unwrap();
    exact("gz", "gz", &data);
    let index = data.len() - 8;
    data[index] ^= 1;
    assert!(test_probe("gz", &data).unwrap().is_none());
}

#[test]
fn tar_padding_and_checksum() {
    let mut data = vec![0; 2048];
    data[0] = b'a';
    data[124..136].copy_from_slice(b"00000000001\0");
    data[148..156].fill(32);
    data[257..262].copy_from_slice(b"ustar");
    let sum = data[..512].iter().map(|&x| u32::from(x)).sum::<u32>();
    data[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    data[512] = 42;
    exact("tar", "tar", &data);
    data[0] ^= 1;
    assert!(test_probe("tar", &data).unwrap().is_none());
}

#[test]
fn seven_zip_checks_both_headers() {
    let mut data = b"7z\xbc\xaf\x27\x1c\0\x04".to_vec();
    data.resize(32, 0);
    data[20] = 2;
    data.extend([1, 0]);
    for (a, b) in [(32..34, 28..32), (12..32, 8..12)] {
        let crc = crc32fast::hash(&data[a]);
        data[b].copy_from_slice(&crc.to_le_bytes());
    }
    exact("7z", "7z", &data);
    for i in [8, 32] {
        data[i] ^= 1;
        assert!(test_probe("7z", &data).unwrap().is_none());
        data[i] ^= 1;
    }
}

#[test]
fn sqlite_stale_size_counter() {
    let mut data = vec![0; 65536];
    data[..16].copy_from_slice(b"SQLite format 3\0");
    data[16..24].copy_from_slice(&[0, 1, 1, 1, 0, 64, 32, 32]);
    data[31] = 1;
    data[100] = 13;
    exact("sqlite", "sqlite", &data);
    data[24] = 1;
    assert!(test_probe("sqlite", &data).unwrap().is_none());
}

#[test]
fn bmp_small_dib() {
    let mut data =
        b"BM\x1e\0\0\0\0\0\0\0\x1a\0\0\0\x0c\0\0\0\x01\0\x01\0\x01\0\x18\0\0\0\0\0".to_vec();
    exact("bmp", "bmp", &data);
    data[18] = 20;
    assert!(test_probe("bmp", &data).unwrap().is_none());
}

#[test]
fn riff_counts_padding_and_rejects_overruns() {
    let mut data = b"RIFF\x10\0\0\0WEBPVP8L\x03\0\0\0abc\0".to_vec();
    exact("riff", "webp", &data);
    data[16] = 5;
    assert!(test_probe("riff", &data).unwrap().is_none());
}

#[test]
fn mp4_large_box_and_no_implicit_eof() {
    let mut data =
        b"\0\0\0\x10ftypqt  \0\0\0\0\0\0\0\x10moov\0\0\0\x08mvhd\0\0\0\x01mdat\0\0\0\0\0\0\0\x11x"
            .to_vec();
    exact("mp4", "mov", &data);
    data[35] = 0;
    assert!(test_probe("mp4", &data).unwrap().is_none());
}

#[test]
fn incremental_pdf_stops_before_next_pdf() {
    let mut data = b"%PDF-1.4\nxref\n0 1\nstartxref\n9\n%%EOF".to_vec();
    exact("pdf", "pdf", &data);
    data.extend(b"\nxref\n");
    let offset = data.len() - 5;
    data.extend(format!("startxref\n{offset}\n%%EOF\r\n").as_bytes());
    let end = data.len();
    data.extend_from_within(..);
    assert_eq!(test_probe("pdf", &data).unwrap().unwrap().size, end as u64);
}

fn ooxml(duplicate: bool) -> Vec<u8> {
    let mut data = Vec::new();
    let mut dir = Vec::new();
    for name in ["[Content_Types].xml", "word/document.xml"] {
        let offset = data.len() as u32;
        let body = b"abc";
        let mut local = [0; 30];
        local[..4].copy_from_slice(b"PK\x03\x04");
        local[4] = 20;
        local[6] = 8;
        local[26] = name.len() as u8;
        data.extend(local);
        data.extend(name.as_bytes());
        data.extend(body);
        data.extend(b"PK\x07\x08");
        local[14..18].copy_from_slice(&crc32fast::hash(body).to_le_bytes());
        local[18] = 3;
        local[22] = 3;
        data.extend(&local[14..26]);
        dir.extend(b"PK\x01\x02\x14\0");
        dir.extend(&local[4..]);
        dir.extend([0; 10]);
        dir.extend(offset.to_le_bytes());
        dir.extend(name.as_bytes());
    }
    let start = data.len() as u32;
    let count = if duplicate {
        dir.extend_from_within(..46 + "[Content_Types].xml".len());
        3u16
    } else {
        2
    };
    data.extend(&dir);
    data.extend(b"PK\x05\x06\0\0\0\0");
    data.extend(count.to_le_bytes());
    data.extend(count.to_le_bytes());
    data.extend((dir.len() as u32).to_le_bytes());
    data.extend(start.to_le_bytes());
    data.extend(b"\x02\0ok");
    data
}

#[test]
fn zip_rejects_repeated_local_payload() {
    assert!(test_probe("zip", &ooxml(true)).unwrap().is_none());
}

#[test]
fn ooxml_descriptor_and_comment() {
    let mut data = ooxml(false);
    exact("zip", "docx", &data);
    data[49] ^= 1;
    assert!(test_probe("zip", &data).unwrap().is_none());
}

const PCM: &[u8] = b"WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x40\x1f\0\0\x01\0\x08\0";

fn riff_bytes(body: &[u8]) -> Vec<u8> {
    [b"RIFF".as_slice(), &(body.len() as u32).to_le_bytes(), body].concat()
}

#[test]
fn wave_unpadded_final_pcm_only() {
    for payload in [b"abc".as_slice(), b"abc\0"] {
        let body = [PCM, b"data\x03\0\0\0", payload].concat();
        exact("riff", "wav", &riff_bytes(&body));
    }
    let body = [PCM, b"data\x03\0\0\0abcJUNK\0\0\0\0"].concat();
    assert!(test_probe("riff", &riff_bytes(&body)).unwrap().is_none());
}

#[test]
fn riff_requires_media_lists() {
    for (prefix, kind, valid, metadata) in [
        (PCM, "wav", b"wavl", b"INFO"),
        (b"AVI ".as_slice(), "avi", b"movi", b"hdrl"),
    ] {
        let body = [prefix, b"LIST\x04\0\0\0", metadata].concat();
        assert!(test_probe("riff", &riff_bytes(&body)).unwrap().is_none());
        let body = [prefix, b"LIST\x04\0\0\0", valid].concat();
        exact("riff", kind, &riff_bytes(&body));
    }
}

#[test]
fn tar_gnu_base256_and_historical_signed_checksum() {
    let mut archive = vec![0; 2048];
    archive[..3].copy_from_slice("éx".as_bytes());
    archive[124] = 0x80;
    archive[135] = 3;
    archive[257..265].copy_from_slice(b"ustar  \0");
    archive[512..515].copy_from_slice(b"abc");
    for size in [3, u64::MAX, u64::MAX - 511] {
        archive[128..136].copy_from_slice(&size.to_be_bytes());
        archive[148..156].fill(b' ');
        let sum = archive[..512]
            .iter()
            .map(|&b| i32::from(b as i8))
            .sum::<i32>();
        archive[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        if size == 3 {
            exact("tar", "tar", &archive);
            archive[1] ^= 1;
            assert!(test_probe("tar", &archive).unwrap().is_none());
        } else {
            assert_eq!(
                test_probe("tar", &archive).unwrap_err().kind(),
                io::ErrorKind::UnexpectedEof
            );
        }
    }
}
