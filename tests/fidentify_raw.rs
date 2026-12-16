//! Compare plain and checked fidentify labels on synthetic files, including
//! inputs with competing headers or no trailer.
use rescue::{Cancel, FileLabel, IdentifyRequest};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

type Case = (&'static str, Vec<u8>, &'static str);

fn local(name: &[u8], data: &[u8]) -> Vec<u8> {
    let mut b = vec![0; 30];
    b[..6].copy_from_slice(b"PK\x03\x04\x14\0");
    b[18..22].copy_from_slice(&(data.len() as u32).to_le_bytes());
    b[26..28].copy_from_slice(&(name.len() as u16).to_le_bytes());
    b.extend_from_slice(name);
    b.extend_from_slice(data);
    b
}

fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    // Exercise the unconditional callbacks on nonzero payloads and
    // compare a one-byte mutation of each registration.
    let rules: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("../src/signatures.json")).unwrap();
    for (key, ext) in [
        ("dxf", "dxf"),
        ("gp2", "gp2"),
        ("hr9", "hr9"),
        ("lso", "lso"),
        ("mfa", "mfa"),
        ("mfg", "mfg"),
        ("mobi", "mobi"),
        ("mus", "mus"),
        ("orf_IIRO", "orf"),
        ("prt", "prt"),
        ("pzf", "pzf"),
        ("rar15fmt", "rar"),
        ("rar50fmt", "rar"),
        ("snag", "snag"),
        ("spf", "spf"),
        ("vfb", "vfb"),
        ("vmg", "vmg"),
        ("xm", "xm"),
        ("xsv", "xsv"),
        ("xz", "xz"),
        ("winzip", "zip"),
        ("ers", "ers"),
        ("smil", "smil"),
        ("vbm", "vbm"),
        ("svg", "svg"),
    ] {
        let hint = if matches!(key, "ers" | "smil" | "vbm" | "svg") {
            "tx?"
        } else {
            ext
        };
        let mut registered = false;
        for rule in rules
            .iter()
            .filter(|r| r["hint"] == hint && r["callback"] == key)
        {
            registered = true;
            let offset = rule["offset"].as_u64().unwrap() as usize;
            let hex = rule["hex"].as_str().unwrap();
            let mut b = vec![0xa5; 271];
            for i in (0..hex.len()).step_by(2) {
                b[offset + i / 2] = u8::from_str_radix(&hex[i..i + 2], 16).unwrap();
            }
            cases.push((hint, b.clone(), ext));
            b[offset] ^= 1;
            cases.push((hint, b, "unknown"));
        }
        assert!(registered, "missing registration {key}");
    }
    for (id, ext) in [
        (1u16, "E01"),
        (99, "E99"),
        (100, "F00"),
        (2199, "Z99"),
        (2200, "E01_02200"),
        (65535, "E01_65535"),
    ] {
        let mut b = b"EVF\t\r\n\xff\0\x01".to_vec();
        b.extend_from_slice(&id.to_le_bytes());
        cases.push(("e01", b, ext));
    }
    for (size, label) in [
        ((1u64 << 41) - 2, "caf"),
        ((1 << 41) - 1, "unknown"),
        (u64::MAX, "unknown"),
    ] {
        let mut b = b"caff\0\x01\0\0desc".to_vec();
        b.extend_from_slice(&size.to_be_bytes());
        cases.push(("caf", b, label));
    }
    let mut fcs = format!("FCS3.0    {:8}{:8}{:8}{:8}{:8}{:8}", 58, 128, 0, 0, 0, 0).into_bytes();
    fcs.extend_from_slice(b"|$ENDDATA|9223372036854775807|");
    cases.push(("fcs", fcs.clone(), "unknown"));
    fcs.extend_from_slice(b"$ENDDATA|250|");
    cases.push(("fcs", fcs.clone(), "fcs"));
    fcs[18..26].copy_from_slice(b"      57");
    cases.push(("fcs", fcs, "unknown"));
    for (header, ext) in [
        ("%!PS-Adobe-3.0 EPSF-3.0", "eps"),
        ("%!PS-Adobe-3.0\nEPSF-", "ps"),
        ("%!PS-Adobe-12345678EPSF-", "eps"),
        ("%!PS-Adobe-123456789EPSF-", "ps"),
    ] {
        cases.push(("ps", header.as_bytes().to_vec(), ext));
    }
    for (tag, ext) in [
        ("<GRISBI>", "gsb"),
        ("<collection type=\"GC", "gcs"),
        ("<Version>QBFSD", "fst"),
        ("<wrapper><svg><html", "svg"),
        ("<html><svg", "html"),
        ("<!DOCTYPE CDXML", "cdxml"),
        ("<!DOCTYPE plist ", "plist"),
        ("<gpx ", "gpx"),
        ("<PremiereData Version=", "prproj"),
        ("<SCRIBUS", "sla"),
        ("<FictionBook", "fb2"),
        ("<office:document", "fods"),
        ("\0<svg", "xml"),
        ("<Archive name=\"Root\">", "xml"),
    ] {
        cases.push((
            "tx?",
            format!("<?xml version=\"1.0\"?>{tag}").into_bytes(),
            ext,
        ));
    }
    for (bom, ext) in [("<Archive", "ghx"), ("<svg", "xml")] {
        cases.push((
            "tx?",
            format!("\u{feff}<?xml version=\"1.0\"?>{bom}").into_bytes(),
            ext,
        ));
    }
    let mut xml = b"<?xml version=\"1.0\"?>".to_vec();
    xml.resize(65536 - 3, b' ');
    xml.extend_from_slice(b"<svg");
    cases.push(("tx?", xml, "xml"));
    cases
}

fn fits(n: u32) -> Vec<u8> {
    let mut bytes = vec![b' '; 5760];
    for (card, text) in bytes.as_chunks_mut::<80>().0.iter_mut().zip([
        "SIMPLE  =                    T",
        "BITPIX  =                    8",
        "NAXIS   =                    1",
        &format!("NAXIS1  = {n:20}"),
        "END",
    ]) {
        card[..text.len()].copy_from_slice(text.as_bytes());
    }
    bytes
}

fn common_cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for (name, data, ext) in [
        (
            "mimetype",
            "application/vnd.oasis.opendocument.spreadsheet",
            "ods",
        ),
        ("mimetype", "application/epub+zip\r\n", "epub"),
        ("mimetype", "application/x-krita", "kra"),
        ("mimetype", "unlisted", "sxw"),
        ("[Content_Types].xml", "xl/word/", "docx"),
        ("[Content_Types].xml", "xl/", "xlsx"),
        ("[Content_Types].xml", "ppt/", "pptx"),
        ("[Content_Types].xml", "visio/", "vsdx"),
        ("Song.xml", "", "xrns"),
        ("Home", "", "sh3d"),
        ("project.json", "", "sb3"),
        ("Index/Document.iwa", "", "numbers"),
        ("META-INF/MANIFEST.MF", "", "zip"),
        ("", "", "unknown"),
    ] {
        cases.push(("zip", local(name.as_bytes(), data.as_bytes()), ext));
    }
    let mut invalid = local(b"test", b"");
    invalid[4] = 9;
    cases.push(("zip", invalid, "unknown"));
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x02\x08\x06".to_vec();
    cases.push(("png", png.clone(), "png"));
    png[24] = 2;
    cases.push(("png", png, "unknown"));
    for (ext, header) in [
        ("mng", b"\x8aMNG\r\n\x1a\n\0\0\0\x1cMHDR"),
        ("jng", b"\x8bJNG\r\n\x1a\n\0\0\0\x10JHDR"),
    ] {
        cases.push(("png", header.to_vec(), ext));
    }
    let mut gif = b"GIF89a\x01\0\x01\0\x87".to_vec();
    gif.resize(781, 0);
    gif.push(0x21);
    cases.push(("gif", gif.clone(), "gif"));
    gif.pop();
    cases.push(("gif", gif, "unknown"));
    let mut jpeg = b"\xff\xd8\xff\xff\xe0\0\x02\xff\xc4\0\x14".to_vec();
    jpeg.extend_from_slice(&[0, 1]);
    jpeg.extend_from_slice(&[0; 16]);
    jpeg.extend_from_slice(b"\xff\xda");
    cases.push(("jpg", jpeg.clone(), "jpg"));
    jpeg[11] = 4;
    cases.push(("jpg", jpeg.clone(), "unknown"));
    jpeg[11] = 0;
    jpeg[12] = 2;
    cases.push(("jpg", jpeg, "unknown"));
    let mut bitmap = b"BM\x41\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0".to_vec();
    cases.push(("bmp", bitmap.clone(), "bmp"));
    bitmap[10] = 65;
    cases.push(("bmp", bitmap, "unknown"));
    for (page, label) in [
        (1u16, "sqlite"),
        (256, "unknown"),
        (512, "sqlite"),
        (513, "unknown"),
    ] {
        let mut b = b"SQLite format 3\0".to_vec();
        b.extend_from_slice(&page.to_be_bytes());
        cases.push(("sqlite", b, label));
    }
    for (size, label) in [(1u64, "7z"), (0x7000_0000_0000_0001, "unknown")] {
        let mut b = b"7z\xbc\xaf'\x1c".to_vec();
        b.resize(20, 0);
        b.extend_from_slice(&size.to_le_bytes());
        cases.push(("7z", b, label));
    }
    for (header, label) in [
        ("%PDF-1.7 <</Linearized 1/L 2199023255551>>", "pdf"),
        ("%PDF-1.4 <</Linearized 1/L 2199023255552>>", "unknown"),
        ("%PDF-1.6 <</Illustrator ", "ai"),
    ] {
        cases.push(("pdf", header.as_bytes().to_vec(), label));
    }
    cases
}

fn media_cases() -> Vec<Case> {
    let mut samples = Vec::new();
    for (hint, data, expected) in [
        ("aif", b"FORM\0\0\0\x04AIFC".as_slice(), "aif"),
        ("aif", b"FORM\0\0\0\x03AIFF", "unknown"),
        ("bz2", b"BZh91AY&SY", "bz2"),
        ("bz2", b"BZh91AY&SX", "unknown"),
        ("mp3", b"ID3\x04\0\0\0\0\0\x20", "mp3"),
        ("mp3", b"ID3\x04\x01\0\0\0\0\x20", "unknown"),
        ("tx?", b"{\\rtf1\\ansi no footer", "rtf"),
        ("tx?", b"{\\rtf1\\ansi\0no footer", "unknown"),
        ("riff", b"RIFF\x04\0\0\0WAVE", "wav"),
        ("riff", b"RIFF\x03\0\0\0WAVE", "unknown"),
        ("riff", b"RIFF\0\0\0\0AVI ", "avi"),
        ("riff", b"RIFF\x04\0\0\0avI ", "unknown"),
        ("riff", b"RIFX\0\0\0\x10Egg!", "aep"),
        ("mov", b"\0\0\0\x14ftypisom", "mp4"),
        ("mov", b"\0\0\0\x15ftypisom", "unknown"),
        ("mov", b"\0\0\0\x10ftypM4A ", "unknown"),
        ("mov", b"\0\0\0\x18ftypM4A ", "m4a"),
        ("mov", b"\0\0\0\x08free\0\0\0\x18ftypqt  ", "mov"),
        ("mov", b"\0\0\0\x0cjP  \r\n\x87\n\0\0\0\x14ftypjp2 ", "jp2"),
        (
            "mkv",
            b"\x1aE\xdf\xa3\x87\x42\x82\x84webm\x18\x53\x80\x67\xff",
            "webm",
        ),
        (
            "mkv",
            b"\x1aE\xdf\xa3\x87\x42\x82\x85webm\x18\x53\x80\x67\xff",
            "unknown",
        ),
        ("tif", b"MM\0*\0\0\0\x07", "unknown"),
        ("tif", b"MM\0*\0\0\0\x08", "tif"),
        ("tif", b"II*\0\x10\0\0\0CR\x02", "cr2"),
        (
            "tif",
            b"II*\0\x08\0\0\0\x01\0\x12\xc6\x01\0\x04\0\0\0\x01\x04\0\0",
            "dng",
        ),
        ("dpx", b"XPDS\0\0\0\0V1.0\0\0\0\0\0\0\x03\0", "dpx"),
        ("dpx", b"XPDS\0\0\0\0V1.0\0\0\0\0\0\0\x02\xff", "unknown"),
    ] {
        samples.push((hint, data.to_vec(), expected));
    }
    let mut au = b".snd".to_vec();
    for n in [24u32, 87, 1, 8000, 2] {
        au.extend_from_slice(&n.to_be_bytes());
    }
    samples.push(("au", au.clone(), "au"));
    au[11] -= 1;
    samples.push(("au", au, "unknown"));
    let mut wv = b"wvpk\x18".to_vec();
    wv.resize(20, 0);
    samples.push(("wv", wv.clone(), "wv"));
    wv[16] = 1;
    samples.push(("wv", wv, "unknown"));
    let mut pcx = vec![0; 126];
    pcx[..4].copy_from_slice(&[10, 5, 1, 8]);
    pcx[64] = 2;
    samples.push(("pcx", pcx.clone(), "pcx"));
    pcx[64] = 3;
    samples.push(("pcx", pcx, "unknown"));
    let mut ico = vec![0; 22];
    ico[..8].copy_from_slice(&[0, 0, 1, 0, 1, 0, 32, 32]);
    ico[14] = 100;
    ico[18] = 22;
    samples.push(("ico", ico.clone(), "ico"));
    ico[18] = 21;
    samples.push(("ico", ico, "unknown"));
    let mut asf = b"\x30\x26\xb2\x75\x8e\x66\xcf\x11\xa6\xd9\0\xaa\0\x62\xce\x6c".to_vec();
    asf.extend_from_slice(&142u64.to_le_bytes());
    asf.extend_from_slice(&[4, 0, 0, 0, 1, 2]);
    asf.extend_from_slice(b"\x91\x07\xdc\xb7\xb7\xa9\xcf\x11\x8e\xe6\x00\xc0\x0c\x20\x53\x65");
    asf.extend_from_slice(&40u64.to_le_bytes());
    asf.extend_from_slice(b"\x40\x9e\x69\xf8\x4d\x5b\xcf\x11\xa8\xfd\x00\x80\x5f\x5c\x44\x2b");
    for _ in 0..3 {
        asf.extend_from_slice(&[0; 16]);
        asf.extend_from_slice(&24u64.to_le_bytes());
    }
    samples.push(("asf", asf.clone(), "wma"));
    asf[46] = 39;
    samples.push(("asf", asf, "unknown"));
    samples
}

fn label(path: &Path, request: &IdentifyRequest) -> io::Result<Option<FileLabel>> {
    let mut hit = None;
    request.run(&[path.to_path_buf()], &Cancel::default(), |_, _, result| {
        hit = result;
        Ok(())
    })?;
    Ok(hit)
}

fn exercise(reference: Option<PathBuf>) -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("sample");
    let mut samples = cases();
    samples.extend(common_cases());
    samples.extend([
        ("pnm", b"P4\n# abc\n".to_vec(), "pbm"),
        ("pnm", b"P2\n# xyz\n".to_vec(), "pgm"),
        ("pnm", b"P6\n# xyz\n".to_vec(), "ppm"),
        ("pnm", b"P6\n# xy\n".to_vec(), "unknown"),
        ("pnm", b"P6\n1 1\n255\nRGB".to_vec(), "unknown"),
        ("fits", fits(2879), "unknown"),
        ("fits", fits(2880), "fits"),
    ]);
    samples.extend(media_cases());
    assert_eq!(samples.len(), 168);
    for (i, (hint, b, expected)) in samples.into_iter().enumerate() {
        fs::write(&path, &b)?;
        let request = IdentifyRequest {
            hints: vec![hint.into()],
            ..Default::default()
        };
        let hit = label(&path, &request)?;
        let ext = hit.as_ref().map_or("unknown", |h| h.extension.as_str());
        assert_eq!(ext, expected, "{i} +{hint}");
        if let Some(exe) = reference.as_ref() {
            let result = Command::new(exe)
                .current_dir(tmp.path())
                .env("HOME", tmp.path())
                .env("LC_ALL", "C")
                .arg(format!("+{hint}"))
                .arg("sample")
                .output()?;
            assert!(result.status.success());
            assert_eq!(
                String::from_utf8_lossy(&result.stdout),
                format!("sample: {ext}\n"),
                "{i} +{hint}"
            );
        }
    }
    Ok(())
}

#[test]
fn plain_labels() -> io::Result<()> {
    exercise(None)
}

#[test]
#[ignore = "requires pinned fidentify in REFERENCE_BIN"]
fn compare_plain_labels() -> io::Result<()> {
    let dir = PathBuf::from(std::env::var_os("REFERENCE_BIN").unwrap());
    exercise(Some(dir.join("fidentify").canonicalize()?))
}

#[test]
fn incomplete_types_stay_out_of_checks_and_recovery() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("sample");
    for (hint, bytes) in [
        ("zip", local(b"Song.xml", b"")),
        ("rar", b"Rar!\x1a\x07\0".to_vec()),
        ("ps", b"%!PS-Adobe-3.0 EPSF-".to_vec()),
    ] {
        fs::write(&path, bytes)?;
        let mut request = IdentifyRequest {
            hints: vec![hint.into()],
            ..Default::default()
        };
        let hit = label(&path, &request)?.unwrap();
        assert!(hit.integrity.is_none() && hit.size.is_none());
        request.check = true;
        assert!(label(&path, &request)?.is_none());
        request.check = false;
        request.time = true;
        assert!(label(&path, &request)?.is_none());
        let opts = rescue::Options {
            formats: vec![hint.into()],
            extended: true,
            ..Default::default()
        };
        assert!(rescue::identify(&path, &opts, &Cancel::default())?.is_none());
        let stats = rescue::run(&path, None, &opts, &Cancel::default(), |_| {})?;
        assert_eq!(stats.files, 0);
    }
    Ok(())
}

#[test]
fn native_extensions_remain_available_to_identify() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("sample");
    let mut tga = vec![0; 12];
    tga[2] = 10;
    tga.extend([2, 0, 1, 0, 24, 0, 0x81, 1, 2, 3]);
    tga.extend([0; 8]);
    tga.extend(b"TRUEVISION-XFILE.\0");
    for (key, bytes) in [
        ("tga", tga),
        ("aac", [0xff, 0xf1, 0x50, 0x80, 0x01, 0, 0, 0].repeat(3)),
        ("pnm", b"P6\n1 1\n255\nRGB".to_vec()),
        ("fits", fits(256)),
    ] {
        fs::write(&path, bytes)?;
        let options = rescue::Options {
            extended: true,
            ..Default::default()
        };
        assert_eq!(
            rescue::identify(&path, &options, &Cancel::default())?
                .unwrap()
                .family,
            key
        );
        for check in [false, true] {
            assert!(
                label(
                    &path,
                    &IdentifyRequest {
                        check,
                        ..Default::default()
                    }
                )?
                .is_none(),
                "{key}"
            );
        }
    }
    Ok(())
}

fn checked_headers(reference: Option<PathBuf>) -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("sample");
    let mut pcx = [0; 126];
    pcx[..4].copy_from_slice(&[10, 5, 1, 8]);
    pcx[64] = 2;
    let mut bad_pcx = pcx;
    bad_pcx[64] = 3;
    let pdf = b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n".repeat(21);
    let cases: &[(&str, &[u8], &str)] = &[
        ("bz2", b"BZh91AY&SY", "bz2"),
        ("bz2", b"BZh91AY&SX", "unknown"),
        ("pcx", &pcx, "pcx"),
        ("pcx", &bad_pcx, "unknown"),
        ("mov", b"\0\0\0\x0cjP  \r\n\x87\n\0\0\0\x14ftypjp2 ", "jp2"),
        (
            "mov",
            b"\0\0\0\x0cjP  \r\n\x87\n\0\0\0\x14ftypisom",
            "unknown",
        ),
        ("tx?", b"{\\rtf1\\ansi no footer", "rtf"),
        ("tx?", b"{\\rtf1\xc0ansi no footer", "unknown"),
        ("tx?", b"{\\rtf1\0ansi no footer", "unknown"),
        ("tx?", b"<?xml version=\"1.0\"?>\n<item>body", "xml"),
        (
            "tx?",
            b"\xef\xbb\xbf<?xml version=\"1.0\"?>\n<item>body",
            "xml",
        ),
        ("tx?", b"<?xml version=\"1.0\"", "unknown"),
        ("pdf", &pdf, "unknown"),
    ];
    for &(hint, bytes, expected) in cases {
        fs::write(&path, bytes)?;
        for hints in [vec![], vec![hint.to_owned()]] {
            let request = IdentifyRequest {
                check: true,
                hints,
                ..Default::default()
            };
            let hit = label(&path, &request)?;
            let ext = hit.as_ref().map_or("unknown", |h| h.extension.as_str());
            assert_eq!(ext, expected, "{hint} {:?}", request.hints);
            if let Some(hit) = &hit {
                assert_eq!(hit.file_size, bytes.len() as u64);
                assert!(hit.size.is_none() && hit.integrity.is_none());
            }
            if let Some(exe) = &reference {
                let output = Command::new(exe)
                    .current_dir(tmp.path())
                    .arg("--check")
                    .args(request.hints.iter().map(|h| format!("+{h}")))
                    .arg("sample")
                    .output()?;
                assert!(output.status.success());
                let out = String::from_utf8_lossy(&output.stdout);
                assert_eq!(out.split_whitespace().nth(1), Some(ext), "{out}");
            }
        }
    }
    Ok(())
}

#[test]
fn checked_headers_without_boundaries_have_no_integrity() -> io::Result<()> {
    checked_headers(None)
}

#[test]
#[ignore = "requires pinned fidentify in REFERENCE_BIN"]
fn compare_checked_headers() -> io::Result<()> {
    let dir = PathBuf::from(std::env::var_os("REFERENCE_BIN").unwrap());
    checked_headers(Some(dir.join("fidentify").canonicalize()?))
}

fn dpx(little: bool, version: u8) -> Vec<u8> {
    let mut b = vec![0; 1667];
    b[..4].copy_from_slice(if little { b"XPDS" } else { b"SDPX" });
    b[8..12].copy_from_slice(&[b'V', version, b'.', b'0']);
    for (at, value) in [(4, 1664u32), (16, 1667), (772, 1), (776, 1)] {
        let bytes = if little {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        };
        b[at..at + 4].copy_from_slice(&bytes);
    }
    b[if little { 770 } else { 771 }] = 1;
    b
}

fn jar() -> Vec<u8> {
    let name = b"META-INF/MANIFEST.MF";
    let mut b = local(name, b"");
    let directory = b.len() as u32;
    b.extend(b"PK\x01\x02\x14\0");
    b.extend_from_within(4..30);
    b.extend([0; 14]);
    b.extend(name);
    let size = b.len() as u32 - directory;
    b.extend(b"PK\x05\x06\0\0\0\0\x01\0\x01\0");
    b.extend(size.to_le_bytes());
    b.extend(directory.to_le_bytes());
    b.extend([0; 2]);
    b
}

#[test]
fn checked_labels_preserve_native_formats_for_identify_and_scan() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("sample");
    let opts = rescue::Options {
        extended: true,
        ..Default::default()
    };
    let cancel = Cancel::default();
    for (bytes, native, checked) in [
        (dpx(true, b'1'), "dpx", None),
        (dpx(false, b'2'), "dpx", None),
        (dpx(false, b'1'), "dpx", Some("dpx")),
        (jar(), "jar", Some("zip")),
    ] {
        fs::write(&path, &bytes)?;
        let hit = rescue::identify(&path, &opts, &cancel)?.unwrap();
        assert_eq!(hit.extension, native);
        let mut found = Vec::new();
        rescue::run(&path, None, &opts, &cancel, |e| {
            if let rescue::Event::Found(f) = e {
                found.push(f.extension);
            }
        })?;
        assert_eq!(found, [native]);
        let request = IdentifyRequest {
            check: true,
            ..Default::default()
        };
        let result = label(&path, &request)?;
        assert_eq!(result.as_ref().map(|h| h.extension.as_str()), checked);
        if let Some(hit) = result {
            assert_eq!(hit.size, Some(bytes.len() as u64));
            assert_eq!(hit.integrity, Some(rescue::Integrity::Structural));
        }
    }
    Ok(())
}

#[test]
fn checked_xml_respects_selectors_and_the_view_limit() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("sample");
    let mut bytes = b"<?xml version=\"1.0\"?>\n".to_vec();
    bytes.extend(b"<item>body\n".repeat(80));
    fs::write(&path, &bytes)?;
    let mut request = IdentifyRequest {
        check: true,
        hints: vec!["txt".into()],
        ..Default::default()
    };
    assert_eq!(label(&path, &request)?.unwrap().extension, "txt");
    request.hints.push("tx?".into());
    let hit = label(&path, &request)?.unwrap();
    assert_eq!(hit.extension, "xml");
    assert!(hit.integrity.is_none() && hit.size.is_none());
    request.hints.remove(0);
    request.max_file_size = 20;
    assert!(label(&path, &request)?.is_none());
    request.max_file_size += 1;
    let hit = label(&path, &request)?.unwrap();
    assert_eq!(hit.extension, "xml");
    assert_eq!(hit.file_size, bytes.len() as u64);
    Ok(())
}
