//! Differential cases for callbacks that can accept truncated inputs.
//! A physically shortened file and a view capped at the same byte must
//! agree on the label, but report their own original lengths.
use rescue::{Cancel, FileLabel, IdentifyRequest, Integrity};
use std::{fs, io, path::Path, process::Command};

type Case = (&'static str, Vec<u8>, &'static str, &'static str);

fn sqlite() -> Vec<u8> {
    let mut b = b"SQLite format 3\0\x10\0".to_vec();
    b.resize(100, 0);
    b[27] = 2;
    b[31] = 2;
    b[95] = 2;
    b
}

fn fits() -> Vec<u8> {
    let mut b = vec![b' '; 320];
    for (card, text) in b.as_chunks_mut::<80>().0.iter_mut().zip([
        "SIMPLE  =                    T",
        "BITPIX  =                    8",
        "NAXIS   =                    1",
        "NAXIS1  =                   16",
    ]) {
        card[..text.len()].copy_from_slice(text.as_bytes());
    }
    b
}

fn mp3() -> Vec<u8> {
    // Five 72-byte MPEG-2.5 Layer III frames after a 20-byte ID3 tag,
    // then another frame whose header is only partly visible at byte 384.
    let mut b = b"ID3\x04\0\0\0\0\0\x0a".to_vec();
    b.resize(20, 0);
    let mut frame = [0u8; 72];
    frame[..4].copy_from_slice(&[0xff, 0xe3, 0x18, 0xc0]);
    b.extend(frame.repeat(6));
    b
}

fn cases() -> Vec<Case> {
    let mut samples = Vec::new();
    for (n, plain, checked) in [
        (16, "unknown", "unknown"),
        (17, "sqlite", "sqlite"),
        (64, "sqlite", "sqlite"),
        (95, "sqlite", "sqlite"),
        (96, "sqlite", "unknown"),
    ] {
        samples.push(("sqlite", sqlite()[..n].to_vec(), plain, checked));
    }
    let mut stale = sqlite();
    stale[95] = 3;
    samples.push(("sqlite", stale, "sqlite", "sqlite"));
    let mut no_pages = sqlite();
    no_pages[31] = 0;
    samples.push(("sqlite", no_pages, "sqlite", "sqlite"));
    for n in [164, 165, 189, 190, 244, 245, 256, 268, 269, 270] {
        let ext = if matches!(n, 165..=189 | 245..=268) {
            "fits"
        } else {
            "unknown"
        };
        samples.push(("fits", fits()[..n].to_vec(), ext, ext));
    }
    for n in 380..=387 {
        let checked = if n <= 382 { "mp3" } else { "unknown" };
        samples.push(("mp3", mp3()[..n].to_vec(), "mp3", checked));
    }
    let mut torrent = b"d8:announce20:http://example.test/4:infod6:lengthi3e4:name4:demo".to_vec();
    assert_eq!(torrent.len(), 64);
    samples.push(("torrent", torrent.clone(), "torrent", "torrent"));
    torrent[11] = b'x';
    samples.push(("torrent", torrent, "unknown", "unknown"));
    for (hint, data, plain, checked) in [
        ("torrent", b"d8:announce".as_slice(), "unknown", "unknown"),
        ("torrent", b"d8:announce0", "torrent", "torrent"),
        ("tx?", b"BEGIN:VCALENDAR", "unknown", "unknown"),
        ("tx?", b"BEGIN:VCALENDAR\n", "ics", "ics"),
        (
            "tx?",
            b"<svg xmlns=\"http://www.w3.org/2000/svg\">",
            "svg",
            "unknown",
        ),
        ("xz", b"\xfd7zXZ", "xz", "unknown"),
        ("xz", b"\xfd7zXZ\0\0Y", "xz", "unknown"),
        ("xz", b"\xfd7zXZ\0\0YZ", "xz", "xz"),
        ("dovecot", b"\0", "dovecot", "unknown"),
        ("mov/mdat", b"\0\0\0\x14mdat", "mov", "unknown"),
        ("mov/mdat", b"der.mdat\" anim=\"", "unknown", "unknown"),
        ("mp3", b"ID3\x04", "mp3", "unknown"),
        ("flac", b"fLaC", "flac", "flac"),
        ("flac", b"fLaC\0\0\x01", "flac", "unknown"),
        ("ogg", b"OggS", "ogg", "unknown"),
        ("mid", b"MThd\0\0\0\x06\0\0\0\x01", "mid", "unknown"),
        ("wv", b"wvpk\x18", "wv", "unknown"),
        ("dpx", b"XPDS\0\0\0\0V1.0\0\0\0\0\x01", "dpx", "unknown"),
        ("caf", b"caff\0\x01\0\0desc", "caf", "unknown"),
        (
            "caf",
            b"caff\0\x01\0\0desc\0\0\0\0\0\0\0\x02x",
            "caf",
            "caf",
        ),
        (
            "mkv",
            b"\x1aE\xdf\xa3\x87\x42\x82\x84webm\x18\x53\x80\x67\x01",
            "webm",
            "webm",
        ),
        (
            "mkv",
            b"\x1aE\xdf\xa3\x87\x42\x82\x84webm\x18\x53\x80\x67\x01\x01",
            "webm",
            "unknown",
        ),
        (
            "riff",
            b"RIFF\x14\0\0\0AVI idx1\x08\0\0\0ABCD",
            "avi",
            "avi",
        ),
        (
            "riff",
            b"RIFF\x14\0\0\0AVI idx1\x08\0\0\0ABC",
            "avi",
            "unknown",
        ),
    ] {
        samples.push((hint, data.to_vec(), plain, checked));
    }
    let mut mov = b"\0\0\0\x14ftypisom".to_vec();
    mov.resize(20, 0);
    mov.extend(b"\0\0\0\x10mdat");
    for (n, checked) in [(19, "unknown"), (20, "mp4"), (27, "mp4"), (28, "unknown")] {
        samples.push(("mov", mov[..n].to_vec(), "mp4", checked));
    }
    let mut ogg = b"OggS".to_vec();
    ogg.resize(27, 0);
    ogg.extend(b"OggS");
    samples.push(("ogg", ogg, "ogg", "unknown"));
    let mut tar = vec![b'a'; 257];
    tar[154] = 0;
    tar.extend(b"ustar");
    samples.push(("tar", tar, "tar", "tar"));
    let mut zip = b"PK\x03\x04\x14".to_vec();
    zip.resize(26, 0);
    zip.push(10);
    samples.push(("zip", zip, "zip", "unknown"));
    let mut gzip = b"\x1f\x8b\x08".to_vec();
    gzip.resize(10, 0);
    // One stored DEFLATE block with no gzip footer.
    gzip.extend(b"\x01\x10\x00\xef\xff0123456789abcdef");
    samples.push(("gz", gzip.clone(), "gz", "unknown"));
    gzip[3] = 0x20;
    samples.push(("gz", gzip, "unknown", "unknown"));
    samples
}

fn read(path: &Path, req: &IdentifyRequest) -> io::Result<Option<FileLabel>> {
    let mut label = None;
    req.run(&[path.to_path_buf()], &Cancel::default(), |_, _, result| {
        label = result;
        Ok(())
    })?;
    Ok(label)
}

fn exercise(reference: Option<&Path>) -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let file = tmp.path().join("sample");
    let longer = tmp.path().join("longer");
    for (i, (hint, data, plain, checked)) in cases().into_iter().enumerate() {
        fs::write(&file, &data)?;
        fs::write(&longer, [data.as_slice(), &[0xa5; 128]].concat())?;
        for hints in [vec![], vec![hint.to_owned()]] {
            for (check, expected) in [(false, plain), (true, checked)] {
                let req = IdentifyRequest {
                    check,
                    hints: hints.clone(),
                    max_file_size: data.len() as u64,
                    ..Default::default()
                };
                let context = format!(
                    "case {i} +{hint} length {} check={check} hints={hints:?}",
                    data.len()
                );
                for path in [&file, &longer] {
                    let result = read(path, &req)?;
                    let label = result.as_ref().map_or("unknown", |h| h.extension.as_str());
                    assert_eq!(label, expected, "{context}");
                    if let Some(hit) = result {
                        assert_eq!(hit.file_size, fs::metadata(path)?.len(), "{context}");
                        if hint == "mp3" && data.len() >= 380 && data.len() <= 386 {
                            assert_eq!(hit.integrity, Some(Integrity::Structural), "{context}");
                            assert_eq!(hit.size, check.then_some(380), "{context}");
                        } else {
                            assert_eq!(hit.integrity, None, "{context}");
                            assert_eq!(hit.size, None, "{context}");
                        }
                    }
                }
                if let Some(exe) = reference {
                    let mut cmd = Command::new(exe);
                    if check {
                        cmd.arg("--check");
                    }
                    let output = cmd
                        .current_dir(tmp.path())
                        .env("HOME", tmp.path())
                        .env("LC_ALL", "C")
                        .args(hints.iter().map(|h| format!("+{h}")))
                        .arg("sample")
                        .output()?;
                    assert!(output.status.success());
                    let line = String::from_utf8_lossy(&output.stdout);
                    assert_eq!(
                        line.split_whitespace().nth(1),
                        Some(expected),
                        "{context} {line}"
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
fn prefixes_and_capped_views() -> io::Result<()> {
    exercise(None)
}

#[test]
#[ignore = "requires pinned fidentify in REFERENCE_BIN"]
fn compare_prefixes() -> io::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var_os("REFERENCE_BIN").unwrap());
    exercise(Some(&dir.join("fidentify").canonicalize()?))
}

#[test]
fn prefix_checks_do_not_change_native_boundaries() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("sample");
    let cancel = Cancel::default();
    for (family, data) in [
        ("sqlite", sqlite()[..64].to_vec()),
        ("fits", fits()[..256].to_vec()),
        ("torrent", b"d8:announce1:x".to_vec()),
    ] {
        fs::write(&path, data)?;
        let req = IdentifyRequest {
            check: true,
            hints: vec![family.into()],
            ..Default::default()
        };
        let hit = read(&path, &req)?.unwrap();
        assert_eq!(hit.extension, family);
        assert!(hit.integrity.is_none() && hit.size.is_none());
        let opts = rescue::Options {
            formats: vec![family.into()],
            extended: true,
            ..Default::default()
        };
        assert!(rescue::identify(&path, &opts, &cancel)?.is_none());
        assert_eq!(rescue::run(&path, None, &opts, &cancel, |_| {})?.files, 0);
    }
    fs::write(&path, &mp3()[..384])?;
    let hit = rescue::identify(&path, &rescue::Options::default(), &cancel)?.unwrap();
    assert_eq!(
        (hit.extension.as_str(), hit.size, hit.integrity),
        ("mp3", 380, Integrity::Structural)
    );
    let req = IdentifyRequest {
        check: true,
        ..Default::default()
    };
    assert!(read(&path, &req)?.is_none());
    Ok(())
}

#[test]
fn mdat_does_not_enable_other_mov_atoms() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let file = tmp.path().join("sample");
    let req = IdentifyRequest {
        hints: vec!["mov/mdat".into()],
        ..Default::default()
    };
    fs::write(&file, b"\0\0\0\x14ftypisom")?;
    assert!(read(&file, &req)?.is_none());
    fs::write(&file, b"\0\0\0\x14mdat")?;
    let hit = read(&file, &req)?.unwrap();
    assert_eq!(
        (hit.family.as_str(), hit.extension.as_str()),
        ("mdat", "mov")
    );
    assert!(hit.integrity.is_none() && hit.size.is_none());
    Ok(())
}
