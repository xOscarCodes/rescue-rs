use rescue::{
    Cancel,
    metadata::{self, Metadata},
};
use std::{fs, io};

fn read(data: &[u8]) -> Metadata {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("recovered.E01");
    fs::write(&file, data).unwrap();
    let result = metadata::read(&file, &Cancel::default()).unwrap();
    assert_eq!(fs::read(file).unwrap(), data);
    result
}

#[test]
fn exif_only_restores_a_timestamp_if_the_corresponding_offset_is_present() {
    let mut tiff = b"II*\0\x08\0\0\0\x02\0".to_vec();
    let entry = |out: &mut Vec<u8>, tag: u16, kind: u16, len: u32, ptr: u32| {
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(len.to_le_bytes());
        out.extend(ptr.to_le_bytes());
    };
    entry(&mut tiff, 0x10e, 2, 9, 95);
    entry(&mut tiff, 0x8769, 4, 1, 38);
    tiff.extend([0, 0, 0, 0, 2, 0]);
    entry(&mut tiff, 0x9003, 2, 20, 68);
    entry(&mut tiff, 0x9011, 2, 7, 88);
    tiff.extend([0; 4]);
    tiff.extend(b"1970:01:01 02:30:00\0+02:30\0Test IMG\0");
    let mut jpeg = b"\xff\xd8\xff\xe0\0\x04ab\xff\xe1".to_vec();
    jpeg.extend(((tiff.len() + 8) as u16).to_be_bytes());
    jpeg.extend(b"Exif\0\0");
    jpeg.extend(&tiff);
    jpeg.extend([255, 217]);
    let m = read(&jpeg);
    assert_eq!(m.suggested_name.as_deref(), Some("Test_IMG"));
    assert_eq!(m.date.as_deref(), Some("1970-01-01T02:30:00+02:30"));
    assert_eq!(m.unix_seconds, Some(0));
    tiff[52] = 0x10;
    let m = read(&tiff);
    assert_eq!(m.date.as_deref(), Some("1970-01-01T02:30:00"));
    assert_eq!(m.unix_seconds, None);
    tiff[48..52].fill(0xff);
    assert_eq!(read(&tiff).date, None);
}

fn png_chunk(out: &mut Vec<u8>, name: &[u8], payload: &[u8]) {
    out.extend((payload.len() as u32).to_be_bytes());
    out.extend(name);
    out.extend(payload);
    out.extend(crc32fast::hash(&[name, payload].concat()).to_be_bytes());
}

#[test]
fn png_checks_metadata_crc_and_dates_after_large_data() {
    let mut p = b"\x89PNG\r\n\x1a\n".to_vec();
    png_chunk(&mut p, b"IHDR", &[0; 13]);
    png_chunk(&mut p, b"IDAT", &vec![0; 1 << 20]);
    png_chunk(&mut p, b"tEXt", b"Title\0../../Garden<1>/\\");
    png_chunk(&mut p, b"tIME", &[7, 232, 2, 29, 0, 0, 0]);
    let m = read(&p);
    assert_eq!(m.suggested_name.as_deref(), Some("Garden_1"));
    assert_eq!(m.date.as_deref(), Some("2024-02-29T00:00:00Z"));
    assert_eq!(m.unix_seconds, Some(1709164800));
    *p.last_mut().unwrap() ^= 1;
    png_chunk(&mut p, b"tIME", &[7, 231, 2, 29, 0, 0, 0]);
    assert_eq!(read(&p).date, None);
}

#[test]
fn pdf_uses_info_instead_of_bookmarks_and_respects_explicit_zone() {
    let pdf = |title: &str| {
        format!(
            "%PDF-1.4\n1 0 obj<</Title (Bookmark)>>endobj\n9 0 obj\n<</Title {title}/ModDate (D:19691231230000-01'00') /Trapped /False>>endobj\ntrailer<</Info 9 0 R>>\n%%EOF"
        )
    };
    let m = read(pdf(r"(Report \(draft\) \062)").as_bytes());
    assert_eq!(m.suggested_name.as_deref(), Some("Report_draft_2"));
    assert_eq!(m.date.as_deref(), Some("1969-12-31T23:00:00-01:00"));
    assert_eq!(m.unix_seconds, Some(0));
    assert_eq!(
        read(pdf("<FEFF00480069>").as_bytes())
            .suggested_name
            .as_deref(),
        Some("Hi")
    );
    assert_eq!(read(pdf("(com1)").as_bytes()).suggested_name, None);
    assert_eq!(
        read(pdf(&format!("({})", "x ".repeat(300))).as_bytes())
            .suggested_name
            .unwrap()
            .len(),
        79
    );
    assert_eq!(
        read(pdf("(Title)").replace("/Info", "/Encrypt").as_bytes()),
        Metadata::default()
    );
}

#[test]
fn gzip_validates_header_checksum_and_preserves_the_original_stem() {
    let mut gz = b"\x1f\x8b\x08\x0a\x00\xf1\x53\x65\0\x03backup.tar\0".to_vec();
    gz.extend((crc32fast::hash(&gz) as u16).to_le_bytes());
    assert_eq!(read(&gz).suggested_name.as_deref(), Some("backup_tar"));
    assert_eq!(read(&gz).date.as_deref(), Some("2023-11-14T22:13:20Z"));
    gz[10] = b'a';
    assert_eq!(read(&gz), Metadata::default());
}

#[test]
fn riff_recognizes_info_tags_with_padding_and_keeps_local_time() {
    let list = b"INFOINAM\x05\0\0\0Song\0\0ICRD\x14\0\0\x002016-02-29 11:22:33\0";
    let mut wav = b"RIFF".to_vec();
    wav.extend((list.len() as u32 + 12).to_le_bytes());
    wav.extend(b"WAVELIST");
    wav.extend((list.len() as u32).to_le_bytes());
    wav.extend(list);
    let m = read(&wav);
    assert_eq!(m.suggested_name.as_deref(), Some("Song"));
    assert_eq!(m.date.as_deref(), Some("2016-02-29T11:22:33"));
    assert_eq!(m.unix_seconds, None);
    wav.pop();
    assert_eq!(read(&wav), Metadata::default());
}

fn zip(extended: bool) -> Vec<u8> {
    // Two stored, empty files. The first is newer, so using the final entry
    // would return the wrong date for both DOS and UTC.
    let (mut data, mut cd) = (Vec::new(), Vec::new());
    for (idx, name) in [b"Summer Trip/one.txt".as_slice(), b"two.txt"]
        .iter()
        .enumerate()
    {
        let mut extra = Vec::new();
        if extended {
            extra.extend(b"UT\x05\0\x01");
            extra.extend((1700000000 - idx as u32).to_le_bytes());
        }
        let mut header = [0; 30];
        header[..4].copy_from_slice(b"PK\x03\x04");
        header[4] = 20;
        header[12..14].copy_from_slice(
            &(((2023 - 1980u16) << 9) | (11 << 5) | (14 - idx as u16)).to_le_bytes(),
        );
        header[26..28].copy_from_slice(&(name.len() as u16).to_le_bytes());
        header[28..30].copy_from_slice(&(extra.len() as u16).to_le_bytes());
        cd.extend(b"PK\x01\x02\x14\0");
        cd.extend(&header[4..]);
        cd.extend([0; 10]);
        cd.extend((data.len() as u32).to_le_bytes());
        cd.extend_from_slice(name);
        cd.extend(&extra);
        data.extend(header);
        data.extend_from_slice(name);
        data.extend(extra);
    }
    let offset = data.len() as u32;
    data.extend(&cd);
    data.extend(b"PK\x05\x06\0\0\0\0\x02\0\x02\0");
    data.extend((cd.len() as u32).to_le_bytes());
    data.extend(offset.to_le_bytes());
    data.extend([0, 0]);
    data
}

#[test]
fn zip_selects_latest_member_time_and_marks_dos_time_as_local() {
    let local = read(&zip(false));
    assert_eq!(local.date.as_deref(), Some("2023-11-14T00:00:00"));
    assert_eq!(local.unix_seconds, None);
    let mut archive = zip(true);
    let m = read(&archive);
    assert_eq!(m.suggested_name.as_deref(), Some("Summer_Trip"));
    assert_eq!(m.date.as_deref(), Some("2023-11-14T22:13:20Z"));
    assert_eq!(m.unix_seconds, Some(1700000000));
    let e = archive.len() - 22;
    archive[e + 12..e + 16].fill(255);
    assert_eq!(read(&archive), Metadata::default());
}

#[test]
fn requires_a_regular_file_and_honors_cancellation() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("empty");
    fs::write(&path, [])?;
    let cancel = Cancel::default();
    assert_eq!(metadata::read(&path, &cancel)?, Metadata::default());
    assert!(metadata::read(dir.path(), &cancel).is_err());
    #[cfg(unix)]
    {
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&path, &link)?;
        assert!(metadata::read(&link, &cancel).is_err());
    }
    cancel.cancel();
    assert_eq!(
        metadata::read(&path, &cancel).unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
    Ok(())
}
