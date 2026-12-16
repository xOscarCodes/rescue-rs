//! Public scanner tests for contiguous ZIP64 archives.
use rescue::{Cancel, Event, Finding, Integrity, Options, run};
use std::{fs, path::Path};

fn scan(image: &Path) -> Vec<Finding> {
    let opts = Options {
        formats: vec!["zip".into()],
        threads: 1,
        extended: true,
        chunk_size: 1 << 20,
        ..Options::default()
    };
    let mut found = Vec::new();
    run(image, None, &opts, &Cancel::default(), |event| {
        if let Event::Found(f) = event {
            found.push(f);
        }
    })
    .unwrap();
    found
}

fn findings(data: &[u8]) -> Vec<Finding> {
    let image = tempfile::NamedTempFile::new().unwrap();
    fs::write(image.path(), data).unwrap();
    scan(image.path())
}

// One STORE member with every central entry placeholder, a version 1
// extensible sector and an ordinary EOCD with saturated count/size/offset.
fn archive(prefix: u32, signed: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let body = b"abcdef";
    let crc = crc32fast::hash(body).to_le_bytes();
    let size = (body.len() as u64).to_le_bytes();
    out.extend(b"PK\x03\x04\x2d\0\x08\0\0\0");
    out.extend([0; 8]); // Time, date, CRC.
    out.extend([255; 8]);
    out.extend(b"\x01\0\x14\0a\x01\0\x10\0");
    out.extend([0; 16]); // Unknown until the data descriptor.
    out.extend(body);
    if signed {
        out.extend(b"PK\x07\x08");
    }
    out.extend(crc);
    out.extend(size);
    out.extend(size);

    let start = out.len() as u32;
    out.extend(b"PK\x01\x02\x2d\0\x2d\0\x08\0\0\0");
    out.extend([0; 4]);
    out.extend(crc);
    out.extend([255; 8]);
    out.extend(b"\x01\0\x24\0\0\0\xff\xff");
    out.extend([0; 6]);
    out.extend([255; 4]);
    out.extend(b"a\x42\0\0\0\x01\0\x1c\0");
    out.extend(size);
    out.extend(size);
    out.extend(u64::from(prefix).to_le_bytes());
    out.extend([0; 4]);

    let record = out.len() as u32;
    out.extend(b"PK\x06\x06");
    out.extend(50u64.to_le_bytes());
    out.extend(b"\x2d\0\x2d\0");
    out.extend([0; 8]);
    out.extend(1u64.to_le_bytes());
    out.extend(1u64.to_le_bytes());
    out.extend(u64::from(record - start).to_le_bytes());
    out.extend(u64::from(start + prefix).to_le_bytes());
    out.extend(b"\x42\0\0\0\0\0"); // Empty extension.
    out.extend(b"PK\x06\x07\0\0\0\0");
    out.extend(u64::from(record + prefix).to_le_bytes());
    out.extend(1u32.to_le_bytes());

    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend([255; 12]);
    out.extend(b"\x02\0ok");
    out
}

#[test]
fn exact_end_and_consistent_offset_origin() {
    for (prefix, counted) in [(false, 0), (true, 0), (true, 4)] {
        for signed in [false, true] {
            let mut data = b"junk!".to_vec();
            if prefix {
                data.extend(b"PK00");
            }
            data.extend(archive(counted, signed));
            let size = data.len() as u64 - 5;
            data.extend(b"other bytes");
            let found = findings(&data);
            assert_eq!(found.len(), 1);
            let f = &found[0];
            assert_eq!((f.offset, f.size), (5, size));
            assert_eq!(f.extension, "zip");
            assert_eq!(f.integrity, Integrity::Structural);
        }
    }
}

#[test]
fn rejects_conflicts_bad_crc_bad_descriptors_and_truncation() {
    let good = archive(0, true);
    let marker = |sig: &[u8]| memchr::memmem::find(&good, sig).unwrap();
    let dd = marker(b"PK\x07\x08");
    let cd = marker(b"PK\x01\x02");
    let record = marker(b"PK\x06\x06");
    let locator = marker(b"PK\x06\x07");
    let end = marker(b"PK\x05\x06");
    for i in [
        31,
        33,
        35,
        43,
        51,
        dd,
        dd + 4,
        dd + 8,
        dd + 16,
        cd + 46,
        cd + 51,
        cd + 53,
        cd + 55,
        cd + 63,
        cd + 71,
        cd + 79,
        record,
        record + 4,
        record + 16,
        record + 24,
        record + 40,
        record + 48,
        locator,
        locator + 4,
        locator + 8,
        locator + 16,
        end + 8,
        end + 12,
        end + 16,
    ] {
        let mut data = good.clone();
        data[i] ^= 1;
        assert!(findings(&data).is_empty(), "mutation at {i}");
    }
    for i in [
        dd + 8,
        cd + 63,
        cd + 71,
        record + 4,
        record + 40,
        record + 48,
        locator + 8,
    ] {
        let mut data = good.clone();
        data[i..i + 8].fill(255);
        assert!(findings(&data).is_empty(), "oversized field at {i}");
    }
    for i in [dd, cd, record, locator, end, good.len() - 1] {
        assert!(findings(&good[..i]).is_empty());
    }
}

#[test]
#[ignore = "requires Python 3 with zipfile and zlib"]
fn python_zipfile() {
    let dir = tempfile::tempdir().unwrap();
    let status = std::process::Command::new("python3")
        .arg("-c")
        .arg(
            r#"
import io, zipfile, pathlib
class Pipe(io.BytesIO):
    def seek(self, *args):
        raise io.UnsupportedOperation()
for dest in (io.BytesIO(), Pipe()):
    with zipfile.ZipFile(dest, 'w', compression=zipfile.ZIP_DEFLATED) as z:
        with z.open('[Content_Types].xml', 'w', force_zip64=True) as f:
            f.write(b'content types' * 5000)
        z.writestr('word/document.xml', b'document')
    pathlib.Path(type(dest).__name__).write_bytes(dest.getvalue())
# Exercise actual raw DEFLATE streams, ZIP64 local sizes, unknown
# lengths, signed descriptors and physical first-member rules.
for ext,names in [
    ('jar', ['META-INF/MANIFEST.MF', 'notes.txt']),
    ('apk', ['META-INF/MANIFEST.MF', 'AndroidManifest.xml', 'classes.dex']),
    ('xpi', ['META-INF/MANIFEST.MF', 'chrome.manifest']),
    ('kmz', ['doc.kml', 'icons/pin.png']),
    ('epub', ['mimetype', 'META-INF/container.xml']),
    ('odt', ['mimetype', 'content.xml']),
]:
    sink = Pipe()
    with zipfile.ZipFile(sink, 'w') as z:
        for name in names:
            info = zipfile.ZipInfo(name)
            info.compress_type = zipfile.ZIP_STORED if name == 'mimetype' else zipfile.ZIP_DEFLATED
            with z.open(info, 'w', force_zip64=True) as member:
                if name == 'mimetype':
                    member.write(b'application/epub+zip' if ext == 'epub' else b'application/vnd.oasis.opendocument.text')
                else:
                    member.write(b'member payload' * 1000)
    pathlib.Path(ext).write_bytes(sink.getvalue())
with zipfile.ZipFile('count', 'w') as z:
    for i in range(65536):
        z.writestr(str(i), b'')
# Exercise the real writer's offset-only extra and unsaturated EOCD.
zipfile.ZIP64_LIMIT = 100
with zipfile.ZipFile('offset', 'w') as z:
    z.writestr('first', b'x' * 200)
    z.writestr('second', b'y')
for path in pathlib.Path('.').iterdir():
    with zipfile.ZipFile(path) as z:
        assert z.testzip() is None
"#,
        )
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(status.success());
    for (name, ext) in [
        ("BytesIO", "docx"),
        ("Pipe", "docx"),
        ("jar", "jar"),
        ("apk", "apk"),
        ("xpi", "xpi"),
        ("kmz", "kmz"),
        ("epub", "epub"),
        ("odt", "odt"),
        ("count", "zip"),
        ("offset", "zip"),
    ] {
        let path = dir.path().join(name);
        let found = scan(&path);
        assert_eq!(found.len(), 1, "{name}");
        assert_eq!(found[0].size, fs::metadata(path).unwrap().len());
        assert_eq!(found[0].extension, ext);
    }
}

#[test]
fn python_force_zip64_local_with_classic_directory_and_descriptor() {
    // Python zipfile, unseekable sink, force_zip64=True, DEFLATE, b"abc" * 100.
    let hex = "504b03042d00080008000000210000000000ffffffffffffffff03001400616263\
               01001000000000000000000000000000000000004b4c4a4e1c45c42100504b0708\
               84b8c4d009000000000000002c01000000000000504b01022d032d000800080000\
               00210084b8c4d0090000002c010000030000000000000000000000800100000000\
               616263504b0506000000000100010031000000560000000000";
    let mut data: Vec<_> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    assert_eq!(findings(&data)[0].size, data.len() as u64);
    data[54] ^= 1;
    assert!(findings(&data).is_empty());
}

// Build STORE archives in local file order. Reversing just the directory
// exercises writers that sort their index independently of the data.
fn package(entries: &[(&str, &[u8])], reverse: bool) -> Vec<u8> {
    let mut data = Vec::new();
    let mut records = Vec::new();
    for &(name, body) in entries {
        let offset = data.len() as u32;
        let mut local = [0; 30];
        local[..4].copy_from_slice(b"PK\x03\x04");
        local[4] = 20;
        local[14..18].copy_from_slice(&crc32fast::hash(body).to_le_bytes());
        local[18..22].copy_from_slice(&(body.len() as u32).to_le_bytes());
        local[22..26].copy_from_slice(&(body.len() as u32).to_le_bytes());
        local[26..28].copy_from_slice(&(name.len() as u16).to_le_bytes());
        data.extend(local);
        data.extend(name.as_bytes());
        data.extend(body);
        let mut central = b"PK\x01\x02\x14\x00".to_vec();
        central.extend(&local[4..]);
        central.extend([0; 10]);
        central.extend(offset.to_le_bytes());
        central.extend(name.as_bytes());
        records.push(central);
    }
    if reverse {
        records.reverse();
    }
    let offset = data.len() as u32;
    for entry in records {
        data.extend(entry);
    }
    let length = data.len() as u32 - offset;
    data.extend(b"PK\x05\x06\0\0\0\0");
    data.extend((entries.len() as u16).to_le_bytes().repeat(2));
    data.extend(length.to_le_bytes());
    data.extend(offset.to_le_bytes());
    data.extend([0; 2]);
    data
}

fn assert_package(data: &[u8], ext: &str) {
    let found = findings(data);
    assert_eq!(found.len(), 1, "expected {ext}");
    assert_eq!(found[0].size, data.len() as u64);
    assert_eq!(found[0].extension, ext);
    assert_eq!(found[0].integrity, Integrity::Structural);
}

#[test]
fn zip_package_names_and_priority_use_verified_members() {
    for (name, ext) in [
        ("doc.kml", "kmz"),
        ("Song.xml", "xrns"),
        ("local.rdf", "celtx"),
        ("Document.xml", "FCStd"),
        ("project.json", "sb3"),
        ("document.json", "sketch"),
        ("atlases/atlas_ID123", "bbdoc"),
        ("QuickLook/Thumbnail.jpg", "pages"),
        ("Index/Document.iwa", "numbers"),
        ("imsmanifest.xml", "notebook"),
        ("mEtA-iNf/Manifest.mF", "jar"),
        ("CHROME.MANIFEST", "xpi"),
        ("AndroidManifest.xml", "apk"),
        ("mathcad/worksheet.xml", "mctx"),
        ("xsd/MindManagerApplication.xsd", "mmap"),
        ("META-INF/", "zip"),
        ("META-INF/CERT.SF", "zip"),
        ("classes.dex", "zip"),
        ("nested/doc.kml", "zip"),
        ("doc.kml/", "zip"),
        ("chrome.manifest.bak", "zip"),
        ("../AndroidManifest.xml", "zip"),
        ("manifest.json", "zip"),
        ("mimetype", "zip"),
        ("META-INF/MANIFEST.MF\0", "zip"),
    ] {
        assert_package(&package(&[(name, b"data")], false), ext);
    }
    for reverse in [false, true] {
        for (name, ext) in [
            ("AndroidManifest.xml", "apk"),
            ("Chrome.Manifest", "xpi"),
            ("META-INF/CERT.RSA", "jar"),
        ] {
            assert_package(
                &package(
                    &[
                        ("META-INF/MANIFEST.MF", b"Manifest-Version: 1.0\r\n\r\n"),
                        (name, b"data"),
                    ],
                    reverse,
                ),
                ext,
            );
        }
        for (name, ext) in [
            ("word/document.xml", "docx"),
            ("xl/workbook.xml", "xlsx"),
            ("ppt/presentation.xml", "pptx"),
            ("visio/document.xml", "vsdx"),
        ] {
            assert_package(
                &package(
                    &[
                        ("META-INF/MANIFEST.MF", b"x"),
                        (name, b"doc"),
                        ("[Content_Types].xml", b"types"),
                    ],
                    reverse,
                ),
                ext,
            );
        }
        assert_package(
            &package(&[("Home", b"file"), ("0", b"room")], reverse),
            "sh3d",
        );
        assert_package(
            &package(&[("Home", b"file"), ("a", b"x"), ("0", b"room")], reverse),
            "zip",
        );
    }
}

#[test]
fn zip_first_mimetype_is_bounded_exact_and_order_independent() {
    for (mime, ext) in [
        ("application/epub+zip", "epub"),
        ("application/epub+zip\r\n", "epub"),
        ("application/vnd.oasis.opendocument.text", "odt"),
        ("application/vnd.oasis.opendocument.graphics", "odg"),
        ("application/vnd.oasis.opendocument.spreadsheet", "ods"),
        ("application/vnd.oasis.opendocument.presentation", "odp"),
        ("application/vnd.sun.xml.writer", "sxw"),
        ("application/vnd.sun.xml.draw", "sxd"),
        ("application/vnd.sun.xml.calc", "sxc"),
        ("application/vnd.sun.xml.impress", "sxi"),
        ("application/x-krita", "kra"),
        ("image/openraster", "ora"),
        ("application/vnd.adobe.indesign-idml-package", "indd"),
        ("application/vnd.adobe.sparkler.project+dcxucf", "xd"),
        ("application/epub+zipXX", "zip"),
        ("application/x-krita-spoof", "zip"),
        ("application/unknown", "zip"),
        ("", "zip"),
    ] {
        let archive = package(
            &[("mimetype", mime.as_bytes()), ("content.xml", b"body")],
            true,
        );
        assert_package(&archive, ext);
    }
    assert_package(
        &package(
            &[("readme", b""), ("mimetype", b"application/epub+zip")],
            true,
        ),
        "zip",
    );
    assert_package(&package(&[("mimetype", &[b'x'; 200])], false), "zip");
    let mut archive = package(&[("mimetype", b"application/epub+zip")], false);
    let mut prefixed = b"PK00".to_vec();
    prefixed.extend(&archive);
    assert_package(&prefixed, "epub");
    let cd = memchr::memmem::find(&archive, b"PK\x01\x02").unwrap();
    for (local, central) in [(6, 8), (8, 10)] {
        let mut opaque = archive.clone();
        opaque[local] = 1;
        opaque[cd + central] = 1;
        assert_package(&opaque, "zip");
    }
    archive[38] ^= 1;
    assert!(findings(&archive).is_empty());
    let mut forged = package(&[("AndroidManifest.xml", b"manifest")], false);
    forged[30] ^= 1;
    assert!(findings(&forged).is_empty());
}
