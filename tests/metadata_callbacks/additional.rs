//! Whole files shared between metadata, carving and upstream comparisons.
use super::*;
use rescue::{Options, organize, run, verify};
use std::time::UNIX_EPOCH;

const PALM_EPOCH: u32 = 2_082_844_800;
const END: u32 = 0xffff_fffe;

fn le(b: &mut [u8], at: usize, val: u32) {
    put(b, at, &val.to_le_bytes());
}

fn palm(time: u32) -> Vec<u8> {
    let mut b = vec![0; 512];
    put(&mut b, 0, b"Pocket Ledger");
    b[33] = 1;
    put(&mut b, 36, &(time - 600).to_be_bytes());
    put(&mut b, 40, &time.to_be_bytes());
    put(&mut b, 60, b"applPckt");
    b[77] = 2;
    put(&mut b, 78, b"tSTR\0\x01");
    put(&mut b, 84, &100u32.to_be_bytes());
    put(&mut b, 88, b"tAIN\0\x01");
    put(&mut b, 94, &498u32.to_be_bytes());
    put(&mut b, 100, b"Enter a new transaction");
    put(&mut b, 498, b"Pocket Ledger\0");
    b
}

fn mlv() -> Vec<u8> {
    let mut b = vec![0; 512];
    put(&mut b, 0, b"MLVI");
    le(&mut b, 4, 512);
    put(&mut b, 8, b"v2.0");
    put(&mut b, 16, b"ClipID42");
    b[24] = 7;
    b[32] = 1;
    le(&mut b, 44, 24000);
    le(&mut b, 48, 1001);
    b
}

// BIFF8 workbook globals, one sheet with a text cell, and zero padding.
fn workbook() -> Vec<u8> {
    fn record(b: &mut Vec<u8>, id: u16, data: &[u8]) {
        b.extend(id.to_le_bytes());
        b.extend((data.len() as u16).to_le_bytes());
        b.extend(data);
    }
    let mut b = Vec::new();
    let mut bof = [0, 6, 5, 0, 0xbb, 0xd, 0xcc, 7, 0x41, 0, 0, 0, 6, 0, 0, 0];
    record(&mut b, 0x809, &bof);
    record(&mut b, 0x85, b"\x29\0\0\0\0\0\x05\0Notes");
    record(&mut b, 10, &[]);
    assert_eq!(b.len(), 41);
    bof[2] = 0x10;
    record(&mut b, 0x809, &bof);
    record(&mut b, 0x204, b"\0\0\0\0\0\0\x08\0\0Expenses");
    record(&mut b, 10, &[]);
    b.resize(4096, 0);
    b
}

fn summary(title: &str, unicode: bool) -> Vec<u8> {
    let mut b = vec![0; 104];
    put(&mut b, 0, &[0xfe, 0xff]);
    le(&mut b, 24, 1);
    put(
        &mut b,
        28,
        b"\xe0\x85\x9f\xf2\xf9\x4f\x68\x10\xab\x91\x08\x00\x2b\x27\xb3\xd9",
    );
    le(&mut b, 44, 48);
    // Code page, last save FILETIME and title. The property table is
    // deliberately in a different order from the serialized properties.
    for (i, n) in [3, 1, 32, 2, 52, 13, 40, 2, 1252, 64]
        .into_iter()
        .enumerate()
    {
        le(&mut b, 52 + 4 * i, n);
    }
    let ticks = (11_644_473_600 + u64::from(UNIX)) * 10_000_000 + 321;
    put(&mut b, 92, &ticks.to_le_bytes());
    le(&mut b, 100, if unicode { 31 } else { 30 });
    let text = format!("{title}\0");
    let bytes = if unicode {
        wide(&text)
    } else {
        text.into_bytes()
    };
    let len = bytes.len() / if unicode { 2 } else { 1 };
    b.extend((len as u32).to_le_bytes());
    b.extend(bytes);
    b.resize(b.len().next_multiple_of(4), 0);
    let len = b.len() as u32;
    le(&mut b, 48, len - 48);
    b
}

fn compound(sector: usize, mini: bool, properties: &[u8]) -> Vec<u8> {
    let n = 4096 / sector;
    let start = 2 + n;
    let blocks = if mini { 2 } else { n };
    let mut b = vec![0; sector * (1 + start + blocks)];
    put(&mut b, 0, b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1");
    b[24] = 0x3e;
    b[26] = if sector == 512 { 3 } else { 4 };
    put(&mut b, 28, &[254, 255, sector.trailing_zeros() as u8, 0, 6]);
    b[40] = u8::from(sector == 4096);
    for (at, val) in [
        (44, 1),
        (48, 1),
        (56, 4096),
        (60, if mini { start as u32 } else { END }),
        (64, u32::from(mini)),
        (68, END),
    ] {
        le(&mut b, at, val);
    }
    b[80..512].fill(255);
    b[sector..sector * 2].fill(255);
    le(&mut b, sector, 0xffff_fffd);
    le(&mut b, sector + 4, END);
    for i in 2..start + blocks {
        le(
            &mut b,
            sector + 4 * i,
            if i + 1 == start || (i >= start && (mini || i + 1 == start + blocks)) {
                END
            } else {
                (i + 1) as u32
            },
        );
    }
    let root = 2 * sector;
    let small = properties.len().div_ceil(64);
    let (root_first, root_len, first, len) = if mini {
        assert!(small >= 2 && small * 64 <= sector);
        (
            (start + 1) as u32,
            (small * 64) as u32,
            (small - 1) as u32,
            properties.len() as u32,
        )
    } else {
        (END, 0, start as u32, 4096)
    };
    let entries = [
        ("Root Entry", root_first, root_len),
        ("Workbook", 2, 4096),
        ("\x05SummaryInformation", first, len),
    ];
    for (i, (name, block, length)) in entries.into_iter().enumerate() {
        let d = &mut b[root + 128 * i..][..128];
        let name = wide(&format!("{name}\0"));
        put(d, 0, &name);
        d[64] = name.len() as u8;
        d[66] = if i == 0 { 5 } else { 2 };
        d[67] = u8::from(i != 2);
        d[68..80].fill(255);
        le(d, 116, block);
        le(d, 120, length);
    }
    le(&mut b, root + 76, 1);
    le(&mut b, root + 128 + 72, 2);
    put(&mut b, 3 * sector, &workbook());
    let p = (start + 1) * sector;
    if mini {
        b[p..p + sector].fill(255);
        // The logical mini-sector order is the reverse of the physical order.
        for (i, data) in properties.chunks(64).enumerate() {
            let k = small - i - 1;
            le(&mut b, p + 4 * k, if k == 0 { END } else { (k - 1) as u32 });
            put(&mut b, p + sector + 64 * k, data);
        }
    } else {
        put(&mut b, p, properties);
    }
    b
}

#[test]
fn palm_clocks_use_the_full_field_without_asserting_a_timezone() {
    for seconds in [UNIX, UNIX + PALM_EPOCH] {
        let b = palm(seconds);
        let md = read(&b);
        assert_eq!(md.date.as_deref(), Some(WALL));
        assert!(md.date_source.is_some());
        assert_eq!(md.unix_seconds, None);
        for (at, bytes) in [
            (33, &[0][..]),
            (36, &(seconds ^ (1 << 31)).to_be_bytes()),
            (40, &[255; 4]),
            (40, &[0; 4]),
            (60, b"book"),
            (72, &[1]),
            (76, &[0; 2]),
            (94, &100u32.to_be_bytes()),
            (94, &512u32.to_be_bytes()),
        ] {
            let mut bad = b.clone();
            put(&mut bad, at, bytes);
            assert_eq!(read(&bad), Metadata::default(), "{at}");
        }
        assert_eq!(read(&b[..97]), Metadata::default());
    }
}

#[test]
fn palm_checks_resource_offsets_beyond_the_header_buffer() {
    let mut b = palm(UNIX);
    let end = 78 + 10 * 8192;
    b.resize(end + 8192, 0);
    put(&mut b, 76, &8192u16.to_be_bytes());
    for i in 0..8192 {
        put(&mut b, 78 + 10 * i, b"tSTR");
        put(&mut b, 82 + 10 * i, &(i as u16).to_be_bytes());
        put(&mut b, 84 + 10 * i, &((end + i) as u32).to_be_bytes());
    }
    assert_eq!(read(&b).date.as_deref(), Some(WALL));
    put(&mut b, end - 4, &u32::MAX.to_be_bytes());
    assert_eq!(read(&b), Metadata::default());
    put(&mut b, 76, &8193u16.to_be_bytes());
    assert_eq!(read(&b), Metadata::default());
}

#[test]
fn compound_names_dates_and_damaged_structures() {
    for sector in [512, 4096] {
        for mini in [true, false] {
            for unicode in [true, false] {
                let b = compound(sector, mini, &summary("../../Project: Ledger", unicode));
                let md = read(&b);
                assert_eq!(md.suggested_name.as_deref(), Some("Project_Ledger"));
                assert_eq!(md.date.as_deref(), Some(UTC));
                assert_eq!(md.unix_seconds, Some(UNIX.into()));
                assert!(md.date_source.is_some() && md.name_source.is_some());
                assert_eq!(read(&b[..b.len() - 1]), Metadata::default());
            }
        }
    }
    let props = summary("LPT2", false);
    let b = compound(512, true, &props);
    assert_eq!(read(&b).suggested_name, None);
    assert_eq!(read(&b).date.as_deref(), Some(UTC));
    for (at, val) in [
        (44, u32::MAX),
        (512 + 4, 1),
        (1024 + 76, u32::MAX),
        (1024 + 128 + 72, 1),
        (1024 + 256 + 116, 99),
        (11 * 512 + 4, 1),
    ] {
        let mut broken = b.clone();
        le(&mut broken, at, val);
        assert_eq!(read(&broken), Metadata::default(), "{at}");
    }
    for (at, val) in [
        (0, 0),
        (28, 0),
        (44, u32::MAX),
        (48, u32::MAX),
        (52, u32::MAX),
        (60, 12),
        (64, 13),
        (68, 40),
        (76, u32::MAX),
    ] {
        let mut bad = props.clone();
        le(&mut bad, at, val);
        assert_eq!(
            read(&compound(512, false, &bad)),
            Metadata::default(),
            "{at}"
        );
    }
    let mut bad = summary("Outside", false);
    le(&mut bad, 104, u32::MAX);
    let md = read(&compound(512, false, &bad));
    assert_eq!(md.suggested_name, None);
    assert_eq!(md.date.as_deref(), Some(UTC));
}

#[test]
fn compound_uses_logical_sector_order_and_checks_individual_values() {
    let mut props = summary("Cross Sector", false);
    // Move the title into the next logical sector, then interchange
    // sectors 11 and 12 in the FAT so the title is physically farther on.
    let field = props.split_off(100);
    props.resize(512, 0);
    props.extend(field);
    let len = props.len() as u32 - 48;
    le(&mut props, 48, len);
    le(&mut props, 68, 512 - 48);
    let mut b = compound(512, false, &props);
    b.copy_within(12 * 512..13 * 512, 13 * 512);
    b[12 * 512..13 * 512].fill(0);
    for (block, next) in [(10, 12), (12, 11), (11, 13)] {
        le(&mut b, 512 + 4 * block, next);
    }
    assert_eq!(read(&b).suggested_name.as_deref(), Some("Cross_Sector"));
    le(&mut b, 512 + 4 * 10, 2); // alias the Workbook
    assert_eq!(read(&b), Metadata::default());

    let mut u = summary("Café Sale", true);
    le(&mut u, 84, 1200);
    le(&mut u, 100, 30);
    le(&mut u, 104, 20); // LPSTR byte length in code page 1200
    let parse = |p: &[u8]| read(&compound(512, true, p));
    assert_eq!(parse(&u).suggested_name.as_deref(), Some("Caf_Sale"));
    for (index, value) in [(108, 0xd800u16), (110, 0), (126, 65)] {
        let mut bad = u.clone();
        put(&mut bad, index, &value.to_le_bytes());
        assert_eq!(parse(&bad).suggested_name, None);
        assert_eq!(parse(&bad).date.as_deref(), Some(UTC));
    }
    let mut bytes = summary("Café Sale", false);
    le(&mut bytes, 84, 65001);
    put(&mut bytes, 92, &u64::MAX.to_le_bytes());
    let title_only = parse(&bytes);
    assert_eq!(title_only.suggested_name.as_deref(), Some("Caf_Sale"));
    assert_eq!(title_only.date, None);
    bytes[108] = 0xff;
    assert_eq!(parse(&bytes), Metadata::default());
}

fn samples() -> [(&'static str, Vec<u8>, &'static str); 4] {
    [
        (
            "xls",
            compound(512, false, &summary("First Ledger", false)),
            "_First_Ledger.xls",
        ),
        (
            "xls",
            compound(512, true, &summary("Mini Ledger", false)),
            "_Mini_Ledger.xls",
        ),
        ("m07", mlv(), ".M07"),
        ("prc", palm(UNIX + PALM_EPOCH), ".prc"),
    ]
}

const GAP: usize = 131072;

fn image(dir: &Path) {
    let mut b = vec![0; 5 * GAP];
    for (i, (_, data, _)) in samples().iter().enumerate() {
        put(&mut b, (i + 1) * GAP, data);
    }
    fs::write(dir.join("test.img"), b).unwrap();
}

#[test]
fn named_copies_retain_the_carved_suffix_and_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    image(dir);
    let raw = dir.join("raw");
    let named = dir.join("named");
    let cancel = Cancel::default();
    let opts = Options {
        formats: vec!["doc".into(), "mlv".into(), "prc".into()],
        extended: true,
        ..Default::default()
    };
    run(&dir.join("test.img"), Some(&raw), &opts, &cancel, |_| {}).unwrap();
    let samples = samples();
    let mut visited = Vec::new();
    let totals = organize(&raw, &named, true, &cancel, |hit, md, set| {
        let i = hit.offset as usize / GAP - 1;
        visited.push(i);
        let (ext, bytes, _) = &samples[i];
        let name = hit.filename.as_ref().unwrap();
        assert_eq!(&hit.extension, ext);
        assert!(name.ends_with(&format!(".{ext}")));
        assert_eq!(set, i < 2);
        assert_eq!(md, &read(bytes));
        assert_eq!(&fs::read(named.join(name)).unwrap(), bytes);
        if i < 2 {
            assert!(name.starts_with(&format!(
                "20240229123456_{}__",
                md.suggested_name.as_ref().unwrap()
            )));
        }
        Ok(())
    })
    .unwrap();
    visited.sort();
    assert_eq!(visited, [0, 1, 2, 3]);
    assert_eq!((totals.files, totals.renamed, totals.times_set), (4, 3, 2));
    assert!(verify(&raw).unwrap().ok() && verify(&named).unwrap().ok());
}

#[test]
#[ignore = "requires pinned photorec and fidentify in REFERENCE_BIN"]
fn reference_recovers_titles_times_split_suffixes_and_payloads() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    image(dir);
    reference(
        dir,
        "photorec",
        &[
            "/d",
            "saved",
            "/cmd",
            "test.img",
            "partition_none,blocksize,512,fileopt,everything,disable,doc,enable,mlv,enable,prc,enable,search",
        ],
    );
    let names: Vec<_> = fs::read_dir(dir.join("saved.1"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    for (i, (_, bytes, suffix)) in samples().iter().enumerate() {
        fs::write(dir.join("sample"), bytes).unwrap();
        let result = reference(dir, "fidentify", &["/check", "/time", "sample"]);
        let label = match i {
            0 | 1 => format!("sample: xls file_size={}", bytes.len()),
            2 => "sample: mlv file_size=512".into(),
            _ => "sample: prc time=1991-04-27T02:29:26+0000".into(),
        };
        assert_eq!(result.trim(), label);
        let name = format!("f{:07}{suffix}", (i + 1) * GAP / 512);
        let path = dir.join("saved.1").join(&name);
        assert!(path.exists(), "{name} {names:?}");
        let got = fs::read(&path).unwrap();

        assert!(
            got.starts_with(bytes),
            "{name} {} {}",
            got.len(),
            bytes.len()
        );
        if i != 3 {
            assert_eq!(got.len(), bytes.len(), "{name}");
        } else {
            assert_eq!(got.len(), GAP);
            assert!(got[bytes.len()..].iter().all(|&v| v == 0));
        }
        let mtime = path
            .metadata()
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        if i < 2 {
            let md = read(bytes);
            assert_eq!(md.unix_seconds, Some(mtime as i64));
            assert_eq!(format!("_{}.xls", md.suggested_name.unwrap()), *suffix);
            assert_eq!(mtime, u64::from(UNIX));
        }
        if i == 3 {
            // The C structure starts the u32 at 38, spanning the end of
            // creation and start of modification, then assumes Unix time.
            assert_eq!(mtime, 672719366);
            assert_eq!(read(bytes).date.as_deref(), Some(WALL));
        }
    }
}

// The marker changes, the stream payload stays fixed. This checks label
// selection without implying that CAD or other software can open the data.
fn compound_labels(compare: bool) {
    let markers = [
        ("__nameid_version1.0", "msg"),
        ("StarDrawDocument3", "sda"),
        ("Scene", "max"),
        ("Licom", "amb"),
        ("UG_PART", "prt"),
        ("PageMaker", "p65"),
        ("JNBVersion", "jnb"),
        ("RSeStorage", "ipt"),
        ("ImagesStore", "albm"),
        ("ApproachDoc", "apr"),
        ("WksSSWorkBook", "xlr"),
        ("swXmlContents", "sldprt"),
        ("ISolidWorksInformation", "sldprt"),
        ("manifest.camxml", "camrec"),
        ("RevitPreview4.0", "rvt"),
        ("file_COMPANY_FILE", "qbb"),
        ("NativeContent_MAIN", "qpw"),
        ("\x05WilcomDesignInformationDDD", "emb"),
    ];
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut paths = vec![];
    for (i, (name, _)) in markers.iter().enumerate() {
        let mut b = compound(512, true, &summary("Ledger", false));
        let d = &mut b[1024 + 128..];
        let name = wide(&format!("{name}\0"));
        d[..64].fill(0);
        put(d, 0, &name);
        d[64] = name.len() as u8;
        let path = dir.join(format!("case{i}"));
        fs::write(&path, b).unwrap();
        paths.push(path);
    }
    let request = rescue::IdentifyRequest {
        hints: vec!["doc".into()],
        check: true,
        time: true,
        ..Default::default()
    };
    let count = request
        .run(&paths, &Cancel::default(), |i, path, label| {
            let label = label.unwrap();
            let (marker, ext) = markers[i];
            assert_eq!(label.extension, ext, "{marker}");
            assert_eq!(label.time.as_deref(), Some(UTC));
            assert_eq!(label.size, Some(6656));
            if compare {
                let case = path.to_str().unwrap();
                let line = reference(dir, "fidentify", &["/check", "/time", case]);
                assert_eq!(
                    line.trim(),
                    format!("{case}: {ext} file_size=6656"),
                    "{marker}"
                );
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(count as usize, markers.len());
}

#[test]
fn compound_directory_markers_match_expected_suffixes() {
    compound_labels(false);
}

#[test]
#[ignore = "requires pinned fidentify in REFERENCE_BIN"]
fn upstream_compound_directory_markers() {
    compound_labels(true);
}
