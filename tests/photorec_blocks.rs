//! Whole-block estimates on a disposable raw image. The portable test
//! checks the same bytes and suffixes as the optional pinned PhotoRec run.
use rescue::{Cancel, Event, Integrity, photorec_cmd, run};
use std::{fs, path::PathBuf, process::Command};

const SLOT: usize = 65536;
const NEXT: usize = SLOT;
const KEYS: &str = "aif au bz2 cab djv doc exr flac flv ico iso lz lzo mid mkv mov pcap plist psb psd rar riff tar tif xz";

struct Case {
    header: Vec<u8>,
    ext: &'static str,
    // First byte count that permits DC_STOP. Zero marks rejection.
    stop: usize,
}
fn case(header: impl AsRef<[u8]>, ext: &'static str, stop: usize) -> Case {
    Case {
        header: header.as_ref().to_vec(),
        ext,
        stop,
    }
}

fn fixture() -> Vec<Case> {
    let mut cases = vec![
        case(b"FORM\0\0\x02\0AIFF", "aif", 520),
        case(b"FORM\0\0\x04\0AIFC", "aif", 1032),
        case(b"FORM\0\0\x08\0ILBMBMHD", "iff", 2056),
        case(b"FORM\0\0\0\x03AIFF", "", 0),
        case(
            b".snd\0\0\0\x18\0\0\x02\0\0\0\0\x02\0\0\x1f\x40\0\0\0\x01",
            "au",
            536,
        ),
        case(b"BZh!1AY&SY", "", 0),
        case(b"BZh11AY&SY", "bz2", NEXT),
        case(b"AT&TFORM\0\0\x04\0", "djv", 1036),
        case(b"MSCF\0\0\0\0\x08\x02", "", 0),
    ];
    let mut cab = vec![0; 36];
    cab[..4].copy_from_slice(b"MSCF");
    cab[8..12].copy_from_slice(&1011u32.to_le_bytes());
    cab[24..26].copy_from_slice(&[3, 1]);
    cases.push(case(cab, "cab", 1011));

    let mut doc = vec![0; 512];
    doc[..8].copy_from_slice(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1");
    doc[26..34].copy_from_slice(&[3, 0, 254, 255, 9, 0, 6, 0]);
    cases.push(case(&doc, "", 0)); // No FAT blocks.
    doc[44] = 1;
    cases.push(case(&doc, "doc", NEXT));
    doc.extend(b"Workbook");
    cases.push(case(doc, "xls", NEXT));
    cases.push(case(b"v/1\x01\x02", "exr", NEXT));
    cases.push(case(b"fLaC\x80\0\0\x22", "flac", NEXT));
    cases.push(case(b"fLaC\0\0\0\x01x\xff", "", 0)); // reserved metadata type
    let mut flv = b"FLV\x01\x05\0\0\0\x09\0\0\0\0\x09\0\x01\xe0".to_vec();
    flv.resize(504, 0);
    flv.extend(491u32.to_be_bytes());
    cases.push(case(&flv, "flv", 520));
    flv[507] ^= 1;
    cases.push(case(flv, "", 0)); // previous tag size mismatch

    let mut ico = b"\0\0\x01\0\x01\0\x20\x20\0\0\x01\0\x20\0".to_vec();
    ico.extend(1024u32.to_le_bytes());
    ico.extend(22u32.to_le_bytes());
    cases.push(case(&ico, "ico", 1046));
    ico[7] = 16;
    cases.push(case(ico, "", 0));
    let mut iso = vec![0; 32768 + 512];
    let desc = &mut iso[32768..];
    desc[..6].copy_from_slice(b"\x01CD001");
    desc[80..84].copy_from_slice(&19u32.to_le_bytes());
    desc[84..88].copy_from_slice(&19u32.to_be_bytes());
    desc[128..130].copy_from_slice(&2048u16.to_le_bytes());
    desc[130..132].copy_from_slice(&2048u16.to_be_bytes());
    cases.push(case(&iso, "iso", 19 * 2048));
    iso[32768 + 87] ^= 1;
    cases.push(case(iso, "iso", NEXT));

    cases.push(case(b"LZIP\x01", "lz", NEXT));
    cases.push(case(b"\x89LZO\0\r\n\x1a\n", "lzo", NEXT));
    cases.push(case(
        b"MThd\0\0\0\x06\0\x01\0\x01\0\x60MTrk\0\0\x01\xe2",
        "mid",
        513,
    ));

    for (kind, ext, size, stop) in [
        ("matroska", "mkv", 0x43ffu16, 22 + 1023),
        ("webm", "webm", 0x7fff, NEXT),
        ("other", "ebml", 0x4400, 19 + 1024),
    ] {
        let mut ebml = b"\x1a\x45\xdf\xa3".to_vec();
        ebml.extend([0x83 + kind.len() as u8, 0x42, 0x82, 0x80 + kind.len() as u8]);
        ebml.extend(kind.as_bytes());
        ebml.extend(b"\x18\x53\x80\x67");
        ebml.extend(size.to_be_bytes());
        cases.push(case(ebml, ext, stop));
    }

    let mut mov = b"\0\0\0\x14ftypisom\0\0\0\0isom".to_vec();
    mov.extend(4076u32.to_be_bytes());
    mov.extend(b"free");
    mov.resize(4096, 0);
    mov.extend(4096u32.to_be_bytes());
    mov.extend(b"mdat");
    mov.resize(8192, 0);
    mov.extend(b"\0\0\0\x18moov");
    cases.push(case(&mov, "mp4", 8224));
    mov[3] = 16;
    cases.push(case(&mov[..20], "", 0));
    cases.push(case(b"\0\0\0\x08wide\0\0\x02\0mdat", "mov", 528));
    cases.push(case(
        b"\0\0\0\x14ftypM4A \0\0\0\0isom\0\0\0\x01mdat\0\0\0\0\0\0\x04\0",
        "m4a",
        1052,
    ));
    cases.push(case(
        b"\0\0\0\x14ftypheic\0\0\0\0isom\0\0\0\x10BAD!",
        "heic",
        28,
    ));
    cases.push(case(b"\0\0\0\x14ftypjp2 ", "jp2", NEXT));

    cases.push(case(b"\xd4\xc3\xb2\xa1\x02\0", "pcap", NEXT));
    cases.push(case(b"bplist00", "plist", NEXT));
    let mut ps = b"8BPS\0\x01\0\0\0\0\0\0\0\x03\0\0\0\x01\0\0\0\x02\0\x08\0\x03".to_vec();
    cases.push(case(&ps, "psd", NEXT));
    ps[5] = 2;
    cases.push(case(&ps, "psb", NEXT));
    ps.extend(2u32.to_be_bytes());
    cases.push(case(ps, "", 0));

    cases.push(case(b"Rar!\x1a\x07\0", "rar", NEXT));
    cases.push(case(b"Rar!\x1a\x07\x01\0", "rar", NEXT));
    cases.push(case(b"RIFF\xf8\x01\0\0WAVE", "wav", 512));
    cases.push(case(b"RIFF\xf9\x01\0\0RMP3", "wav", 513));
    cases.push(case(b"RIFF\xf9\x01\0\0WEBP", "webp", 513));
    cases.push(case(
        b"RIFF\x10\0\0\0AVI LIST\x04\0\0\0movi00db\0\x04\0\0",
        "avi",
        1064,
    ));
    cases.push(case(b"RIFX\0\0\x04\0Egg!", "aep", NEXT));

    let mut tar = vec![0; 1024];
    tar[257..263].copy_from_slice(b"ustar\0");
    tar[512..520].copy_from_slice(b"bplist00"); // first member data
    // Exercise both a standalone TAR and one immediately after an
    // open-ended estimate. The preceding block differs on a 512-byte grid.
    cases.insert(0, case(&tar, "tar", NEXT));
    cases.push(case(tar, "tar", NEXT));
    cases.push(case(b"II*\0\x08\0\0\0", "tif", NEXT));
    cases.push(case(b"II*\0\x10\0\0\0CR\x02", "cr2", NEXT));
    cases.push(case(
        b"MM\0*\0\0\0\x08\0\x01\xc6\x12\0\x01\0\0\0\x04\x01\x04\0\0",
        "dng",
        NEXT,
    ));
    cases.push(case(b"\xfd7zXZ\0\0", "xz", NEXT));
    cases.push(case(b"RIFF\x04\0\0\0WAVE", "wav", 12));
    cases.push(case(b"MM\0*\0\0\0\x04", "", 0));
    cases.push(case(
        b"\0\0\0\x01mdat\xff\xff\xff\xff\xff\xff\xff\xff",
        "",
        0,
    ));
    cases.push(case(
        b"\x1a\x45\xdf\xa3\x01\xff\xff\xff\xff\xff\xff\xff",
        "",
        0,
    ));
    cases
}

fn compare(reference: bool) {
    let cases = fixture();
    let mut image = vec![0u8; SLOT * (cases.len() + 2)];
    for (slot, c) in image[SLOT..].chunks_mut(SLOT).zip(&cases) {
        slot[..c.header.len()].copy_from_slice(&c.header);
    }
    let keys = KEYS
        .split_ascii_whitespace()
        .map(|k| format!("{k},enable"))
        .collect::<Vec<_>>()
        .join(",");
    for block in [512, 1024, 4096] {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let src = base.join("blocks.img");
        fs::write(&src, &image).unwrap();
        let script = format!(
            "partition_none,fileopt,everything,disable,{keys},options,paranoid_no,blocksize,{block},wholespace,search"
        );
        let cancel = Cancel::default();
        let opts = photorec_cmd::parse(&script)
            .unwrap()
            .with_scan_buffers(2, 33001)
            .unwrap()
            .resolve(&src, 512, &cancel)
            .unwrap();
        let out = base.join("rust");
        let mut files = vec![];
        run(&src, Some(&out), &opts, &cancel, |e| {
            if let Event::Found(f) = e {
                assert_eq!(f.integrity, Integrity::Estimated);
                let name = f.filename.unwrap();
                assert!(name.contains(".estimated."));
                files.push((f.extension, fs::read(out.join(name)).unwrap()));
            }
        })
        .unwrap();
        let mut expected = vec![];
        for (i, c) in cases.iter().enumerate() {
            if c.stop != 0 {
                let start = (i + 1) * SLOT;
                if i != 0 && c.ext == "tar" && block == 512 {
                    // This TAR header finished the preceding RIFX. The
                    // scanner clears the lookbehind after saving a file.
                    expected.push(("tar".into(), image[start..start + 512].to_vec()));
                    expected.push(("plist".into(), image[start + 512..start + SLOT].to_vec()));
                    continue;
                }
                expected.push((
                    c.ext.to_owned(),
                    image[start..start + c.stop.next_multiple_of(block)].to_vec(),
                ));
            }
        }
        expected.sort();
        let check = |mut actual: Vec<(String, Vec<u8>)>, implementation: &str| {
            let summary = |files: &[(String, Vec<u8>)]| {
                files
                    .iter()
                    .map(|(ext, data)| (ext.clone(), data.len(), crc32fast::hash(data)))
                    .collect::<Vec<_>>()
            };
            actual.sort();
            assert_eq!(
                summary(&actual),
                summary(&expected),
                "{implementation}, block {block}"
            );
            assert!(actual == expected, "{implementation}, block {block}");
        };
        check(files, "Rust");
        if reference {
            let exe = PathBuf::from(std::env::var_os("REFERENCE_BIN").unwrap())
                .join("photorec")
                .canonicalize()
                .unwrap();
            let result = Command::new(exe)
                .current_dir(base)
                .env("HOME", base)
                .args(["/d", "reference", "/cmd", "blocks.img", &script])
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
            let mut pinned = vec![];
            for entry in fs::read_dir(base.join("reference.1")).unwrap() {
                let path = entry.unwrap().path();
                if !path.ends_with("report.xml") {
                    pinned.push((
                        path.extension().unwrap().to_str().unwrap().to_owned(),
                        fs::read(path).unwrap(),
                    ));
                }
            }
            check(pinned, "PhotoRec");
        }
        assert!(fs::read(&src).unwrap() == image);
    }
}

#[test]
fn additional_block_estimates() {
    compare(false);
}

#[test]
#[ignore = "requires a trusted pinned PhotoRec build in REFERENCE_BIN"]
fn compare_photorec_block_estimates() {
    compare(true);
}

#[test]
fn mov_estimates_respect_caps_and_normal_validation() -> std::io::Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("movie.img");
    // A well-formed atom length extending far beyond the end of the image.
    fs::write(&path, b"\0\0\0\x01mdat\0\0\x7f\xff\xff\xff\xff\xff")?;
    fs::OpenOptions::new()
        .write(true)
        .open(&path)?
        .set_len((16 << 20) + 4096)?;
    let cancel = Cancel::default();
    let mut opts = photorec_cmd::parse("partition_none,fileopt,everything,disable,mov,enable,options,paranoid_no,blocksize,4096,search")?
        .resolve(&path,512,&cancel)?;
    let scan = |opts: &rescue::Options| run(&path, None, opts, &cancel, |_| {}).map(|s| s.bytes);
    assert_eq!(scan(&opts)?, 16 << 20);
    opts.length = Some(2049);
    assert_eq!(scan(&opts)?, 2049);
    opts.max_file_size = 777;
    assert_eq!(scan(&opts)?, 777);
    opts.paranoid_no = false;
    assert_eq!(scan(&opts)?, 0);
    Ok(())
}
