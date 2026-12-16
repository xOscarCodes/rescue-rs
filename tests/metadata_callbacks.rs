//! Synthetic header fixtures, shared by offline and opt-in upstream tests.
use rescue::{
    Cancel,
    metadata::{self, Metadata},
};
use std::{fs, path::Path, process::Command};

const UNIX: u32 = 1_709_210_096;
const WALL: &str = "2024-02-29T12:34:56";
const UTC: &str = "2024-02-29T12:34:56Z";

fn put(b: &mut [u8], at: usize, x: &[u8]) {
    b[at..at + x.len()].copy_from_slice(x);
}

fn sample(entries: &[(usize, &[u8])]) -> Vec<u8> {
    let mut b = vec![0; 16384];
    for &(at, data) in entries {
        put(&mut b, at, data);
    }
    b
}

fn read(data: &[u8]) -> Metadata {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("sample");
    fs::write(&path, data).unwrap();
    metadata::read(&path, &Cancel::default()).unwrap()
}

type Fixture = (&'static str, Vec<u8>, &'static str);

fn clocks() -> Vec<Fixture> {
    let stamp = UNIX.to_le_bytes();
    let filetime = ((11_644_473_600u64 + u64::from(UNIX)) * 10_000_000 + 123).to_le_bytes();
    let micro = (u64::from(UNIX) * 1_000_000 + 456).to_le_bytes();
    let mut arj = sample(&[
        (0, b"\x60\xea\x20\0\x1e\x03\x01\x02\0\0\x02"),
        (12, &1u32.to_le_bytes()),
        (16, &stamp),
    ]);
    let crc = crc32fast::hash(&arj[4..36]);
    put(&mut arj, 36, &crc.to_le_bytes());
    let mut fits = vec![b' '; 5760];
    for (i, card) in [
        "SIMPLE  =                    T",
        "BITPIX  =                    8",
        "NAXIS   =                    1",
        "NAXIS1  =                 2880",
        "CREA_DAT= '2024-02-29T12:34:56'",
        "END",
    ]
    .iter()
    .enumerate()
    {
        put(&mut fits, 80 * i, card.as_bytes());
    }
    const ASF_HEADER: &[u8] = b"\x30\x26\xb2\x75\x8e\x66\xcf\x11\xa6\xd9\0\xaa\0\x62\xce\x6c";
    const ASF_PROPERTIES: &[u8] = b"\xa1\xdc\xab\x8c\x47\xa9\xcf\x11\x8e\xe4\0\xc0\x0c\x20\x53\x65";
    const EVENT: &[u8] = b"BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nDTSTART:20240229T123456Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let mut cases = Vec::from([
        ("arj", arj, UTC),
        (
            "asf",
            sample(&[
                (0, ASF_HEADER),
                (16, &206u64.to_le_bytes()),
                (24, b"\x04\0\0\0\x01\x02"),
                (30, ASF_PROPERTIES),
                (46, &104u64.to_le_bytes()),
                (70, &16384u64.to_le_bytes()),
                (78, &filetime),
                (150, &24u64.to_le_bytes()),
                (174, &24u64.to_le_bytes()),
                (198, &24u64.to_le_bytes()),
            ]),
            UTC,
        ),
        (
            "cow",
            sample(&[
                (0, b"QFI\xfb\0\0\0\x01"),
                (20, &UNIX.to_be_bytes()),
                (32, &[12, 9]),
            ]),
            UTC,
        ),
        (
            "ddf",
            sample(&[
                (0, b"DDF\x05"),
                (16, &[64]),
                (24, &[0, 2]),
                (63, b"2024-02-29_123456"),
            ]),
            WALL,
        ),
        (
            "fat",
            sample(&[
                (0, b".          \x10"),
                (32, b"..         \x10"),
                (22, &[0x5c, 0x64, 0x5d, 0x58, 17]),
            ]),
            WALL,
        ),
        (
            "dpx",
            sample(&[
                (0, b"SDPX"),
                (8, b"V1.0"),
                (16, &16384u32.to_be_bytes()),
                (136, b"2024:02:29:12:34:56"),
            ]),
            WALL,
        ),
        (
            "ds2",
            sample(&[(0, b"\x03ds2"), (38, b"240229123456240229124456")]),
            WALL,
        ),
        (
            "dss",
            sample(&[(0, b"\x02dss"), (38, b"240229123456240229124456")]),
            WALL,
        ),
        (
            "dump",
            sample(&[(0, &[1]), (4, &stamp), (24, &60012u32.to_le_bytes())]),
            UTC,
        ),
        (
            "exe",
            sample(&[
                (0, b"MZ"),
                (60, &[128]),
                (128, b"PE\0\0\x4c\x01\x01\0"),
                (136, &stamp),
                (150, &[2]),
            ]),
            UTC,
        ),
        ("fits", fits, WALL),
        (
            "journal",
            sample(&[
                (0, b"LPKSHHRH"),
                (88, &272u64.to_le_bytes()),
                (96, &16112u64.to_le_bytes()),
                (184, &micro),
            ]),
            UTC,
        ),
        (
            "pyc",
            sample(&[(0, b"\x03\xf3\r\n"), (4, &stamp), (8, b"c")]),
            UTC,
        ),
        (
            "reg",
            sample(&[(0, b"regf"), (12, &filetime), (20, &[1])]),
            UTC,
        ),
        (
            "sp3",
            sample(&[(0, &[3, 1]), (8, &[0xe8, 7, 2, 29, 12, 34, 56])]),
            WALL,
        ),
        (
            "steuer2014",
            sample(&[
                (0, b"R&S\x1a\x11\x01\x01\0"),
                (8, &[18]),
                (12, &[18]),
                (16, b"Feb 29 2024 12:34:56"),
            ]),
            WALL,
        ),
        ("ics", EVENT.to_vec(), UTC),
    ]);
    for (kind, magic) in [("orf", b"IIRO"), ("rw2", b"IIU\0"), ("wdp", b"II\xbc\x01")] {
        cases.push((
            kind,
            sample(&[
                (0, magic),
                (4, &[8]),
                (8, b"\x01\0\x32\x01\x02\0\x14\0\0\0\x1a"),
                (26, b"2024:02:29 12:34:56\0"),
            ]),
            WALL,
        ));
    }
    cases
}

#[test]
fn header_clocks_keep_wall_time_distinct_from_utc() {
    for (kind, data, expected) in clocks() {
        let m = read(&data);
        assert_eq!(m.date.as_deref(), Some(expected), "{kind}");
        assert!(m.date_source.is_some(), "{kind}");
        assert_eq!(
            m.unix_seconds,
            (expected == UTC).then_some(i64::from(UNIX)),
            "{kind}"
        );
        for n in [0, 1, 2, 4, 7, 11] {
            assert_eq!(
                read(&data[..n]),
                Metadata::default(),
                "{kind} truncated at {n}"
            );
        }
    }
}

fn reference(dir: &Path, tool: &str, args: &[&str]) -> String {
    let root = std::env::var_os("REFERENCE_BIN").expect("set REFERENCE_BIN");
    let run = Command::new(Path::new(&root).join(tool).canonicalize().unwrap())
        .args(args)
        .current_dir(dir)
        .env("TZ", "UTC")
        .env("LC_ALL", "C")
        .env("HOME", dir)
        .env("TERM", "dumb")
        .output()
        .unwrap();
    assert!(run.status.success(), "{tool} {run:?}");
    String::from_utf8_lossy(&run.stdout).into_owned()
}

#[test]
#[ignore = "requires upstream fidentify in REFERENCE_BIN"]
fn fidentify_time() {
    let dir = tempfile::tempdir().unwrap();
    for (kind, b, _) in clocks() {
        fs::write(dir.path().join("sample"), &b).unwrap();
        let result = reference(dir.path(), "fidentify", &["/time", "sample"]);
        let stamp = read(&b).date.unwrap();
        let expected = format!("sample: {kind} time={}+0000", stamp.trim_end_matches('Z'));
        let found = result.trim();
        match kind {
            // Header parsing clears the primary date before the data check.
            "fits" => assert_eq!(found, "sample: fits"),
            // file_sp3.c subtracts one from the day of the month.
            "sp3" => assert_eq!(found, "sample: sp3 time=2024-02-28T12:34:56+0000"),
            // The upstream strptime path does not initialize tm_isdst.
            "steuer2014" => assert!(
                found == expected || found == "sample: steuer2014 time=2024-02-29T11:34:56+0000",
                "{found}"
            ),
            _ => assert_eq!(found, expected),
        }
    }
}

fn wide(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn pe(name: &str) -> Vec<u8> {
    fn block(key: &str, kind: u16, value: &[u8], children: &[u8]) -> Vec<u8> {
        let mut b = vec![0; 6];
        put(&mut b, 2, &((value.len() / 2) as u16).to_le_bytes());
        put(&mut b, 4, &kind.to_le_bytes());
        b.extend(wide(key));
        b.extend([0; 2]);
        b.resize(b.len().next_multiple_of(4), 0);
        b.extend(value);
        b.extend(children);
        let len = b.len() as u16;
        put(&mut b, 0, &len.to_le_bytes());
        b
    }
    let entry = block("OriginalFilename", 1, &wide(&format!("{name}\0")), &[]);
    let table = block("040904b0", 1, &[], &entry);
    let info = block("StringFileInfo", 1, &[], &table);
    let root = block("VS_VERSION_INFO", 0, &[], &info);
    let mut b = sample(&[
        (0, b"MZ"),
        (60, &[128]),
        (128, b"PE\0\0\x4c\x01\x01\0"),
        (136, &UNIX.to_le_bytes()),
        (148, &[224, 0, 2, 0]),
        (152, &[0x0b, 1]),
        (376, b".rsrc"),
        (388, &4096u32.to_le_bytes()),
        (392, &1024u32.to_le_bytes()),
        (396, &512u32.to_le_bytes()),
        (584, &4192u32.to_le_bytes()),
        (588, &(root.len() as u32).to_le_bytes()),
        (608, &root),
    ]);
    for (pos, id, next) in [
        (512, 16u32, 0x80000018u32),
        (536, 1, 0x80000030),
        (560, 1033, 72),
    ] {
        put(&mut b, pos + 14, &[1]);
        put(&mut b, pos + 16, &id.to_le_bytes());
        put(&mut b, pos + 20, &next.to_le_bytes());
    }
    b
}

fn names() -> Vec<Fixture> {
    let mut lzh = sample(&[(0, b"\x1f\0-lh5-"), (19, b"\x20\0\x09Scout.txt")]);
    lzh[1] = lzh[2..33].iter().copied().fold(0, u8::wrapping_add);
    const EXT_DIR: &[u8] = b"\x20\0\0\0\x0c\0\x01\x02.\0\0\0\x02\0\0\0\xf4\x03\x02\x02..";
    const HTML: &[u8] =
        b"<!DOCTYPE html><html><head><title>Album</title></head><body>First album</body></html>";
    const FODS: &[u8] = b"<?xml version=\"1.0\"?><office:document xmlns:office=\"urn:test\" xmlns:dc=\"urn:test\"><office:meta><dc:title>Charts</dc:title></office:meta></office:document>";
    const GETRS: &str = "<?xml version=\"1.0\" encoding=\"UTF-16\"?><!--GETRSFileHeaderSize=0x00000800--><root><filename>Beach</filename></root>";
    let mut cases = Vec::from([
        ("exe", pe("Player.exe"), "Player"),
        (
            "d2s",
            sample(&[(0, b"\x55\xaa\x55\xaa\x60\0\0\0\0\x40"), (20, b"Scout")]),
            "Scout",
        ),
        (
            "exs",
            sample(&[(0, b"\x01\x01\0\0\x28\0\0\0"), (16, b"TBOSFlute")]),
            "Flute",
        ),
        ("lzh", lzh, "Scout"),
        (
            "nds",
            sample(&[(0, b"River"), (192, b"\x24\xff\xae\x51\x69\x9a")]),
            "River",
        ),
        (
            "par2",
            sample(&[
                (0, b"PAR2\0PKT\x80"),
                (48, b"PAR 2.0\0FileDesc"),
                (120, b"Garden"),
                (128, b"PAR2\0PKT\x80\x03"),
            ]),
            "Garden",
        ),
        (
            "pf",
            sample(&[
                (0, b"\x17\0\0\0SCCA"),
                (12, &16384u32.to_le_bytes()),
                (16, &wide("Editor")),
            ]),
            "Editor",
        ),
        (
            "pzh",
            sample(&[(2500, b"\0\0\x018.0\0\x02\x05\x03Forest")]),
            "Forest",
        ),
        (
            "qbb",
            sample(&[
                (0, b"\x45\x86\0\0\x06\0\x02\0"),
                (14, b"\x45\x86\x02\0\x1c"),
                (28, &4096u32.to_le_bytes()),
                (42, b"\x06\0Ledger"),
            ]),
            "Ledger",
        ),
        (
            "r3d",
            sample(&[(0, b"\0\0\x40\0RED1\0\0R1"), (67, b"Clip_01.R3D")]),
            "Clip_01",
        ),
        (
            "rpm",
            sample(&[(0, b"\xed\xab\xee\xdb\x03"), (10, b"viewer")]),
            "viewer",
        ),
        (
            "wld",
            sample(&[
                (0, b"\xc2\0\0\0relogic\x02"),
                (26, &[64]),
                (64, b"\x05North"),
            ]),
            "North",
        ),
        (
            "mov",
            sample(&[(0, b"\0\0\0\x14ftypqt  "), (16, b"qt  \0\0\x3f\xecmdat")]),
            "ftyp",
        ),
        (
            "mft",
            sample(&[
                (0, b"FILE\x30\0\x03"),
                (20, &[56]),
                (24, &[128]),
                (28, &[0, 4]),
                (44, &[79]),
            ]),
            "record_79",
        ),
        ("extdir", sample(&[(0, EXT_DIR)]), "inode_32"),
        (
            "ext",
            sample(&[
                (0, &256u32.to_le_bytes()),
                (4, &32768u32.to_le_bytes()),
                (20, &[1]),
                (32, &8192u32.to_le_bytes()),
                (36, &8192u32.to_le_bytes()),
                (40, &64u32.to_le_bytes()),
                (56, b"\x53\xef"),
                (76, &[1]),
                (88, &[128]),
                (90, &[1]),
            ]),
            "sb_8193",
        ),
        (
            "fat",
            sample(&[
                (0, b".          \x10"),
                (32, b"..         \x10"),
                (26, &[17]),
            ]),
            "cluster_17",
        ),
        ("html", sample(&[(0, HTML)]), "Album"),
        ("fods", sample(&[(0, FODS)]), "Charts"),
        ("xml", sample(&[(0, &wide(GETRS))]), "Beach"),
    ]);
    for (kind, stride, pos) in [("ts", 188, 0), ("m2ts", 192, 4)] {
        let mut b = vec![0; stride * 440];
        for packet in b.chunks_exact_mut(stride) {
            put(packet, pos, &[0x47, 0x41, 0x23, 0x10]);
        }
        cases.push((kind, b, "pid_291"));
    }
    cases
}

#[test]
fn names_require_valid_fields_before_sanitization() {
    for (kind, b, expected) in names() {
        let m = read(&b);
        assert_eq!(m.suggested_name.as_deref(), Some(expected), "{kind}");
        assert!(m.name_source.is_some());
        assert_eq!(read(&b[..7]), Metadata::default(), "{kind}");
    }
}

#[test]
#[ignore = "requires upstream photorec in REFERENCE_BIN"]
fn photorec_names() {
    let dir = tempfile::tempdir().unwrap();
    let cases = names();
    let mut image = vec![0; (cases.len() + 1) * 131072];
    for (index, (_, b, _)) in cases.iter().enumerate() {
        put(&mut image, index * 131072, b);
    }
    fs::write(dir.path().join("sample.img"), image).unwrap();
    reference(
        dir.path(),
        "photorec",
        &[
            "/d",
            "saved",
            "/cmd",
            "sample.img",
            "partition_none,blocksize,512,fileopt,ts,enable,search",
        ],
    );
    let names: Vec<_> = fs::read_dir(dir.path().join("saved.1"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    for (index, (kind, b, _)) in cases.iter().enumerate() {
        let name = format!("f{:07}", index * 256);
        let expected = read(b).suggested_name.unwrap();
        let found = names.iter().find(|n| n.starts_with(&name));
        if matches!(*kind, "mft" | "extdir" | "ext" | "fat") {
            // These modules have recover=0. Their hints are checked offline.
            assert!(found.is_none(), "{kind} {found:?}");
        } else if *kind == "exe" {
            // PhotoRec sanitizes the dot in Player.exe and drops the normal
            // extension. Rescue suggests the stem and keeps suffixes separate.
            assert_eq!(found, Some(&format!("{name}_{expected}_exe")));
        } else {
            let ext = if *kind == "m2ts" { "ts" } else { kind };
            assert_eq!(found, Some(&format!("{name}_{expected}.{ext}")), "{kind}");
        }
    }
}

#[test]
fn damaged_dates_are_not_normalized_or_guessed() {
    let cases = clocks();
    for (kind, offset, invalid) in [
        ("arj", 36, b"\0\0\0\0".as_slice()),  // broken CRC
        ("asf", 46, &u64::MAX.to_le_bytes()), // child outside the parent
        ("cow", 7, &[2]),                     // cluster size in v2, no mtime
        ("ddf", 16, &[7]),
        ("dss", 40, b"0230"),
        ("ds2", 50, b"x"),
        ("dump", 24, &[1]),
        ("fat", 24, &[0, 0]),
        ("dpx", 149, b"60"),
        ("exe", 60, &u32::MAX.to_le_bytes()),
        ("fits", 320, b"END     "),
        ("journal", 96, &u64::MAX.to_le_bytes()),
        ("pyc", 8, &[0]),
        ("reg", 12, &[0; 8]),
        ("sp3", 11, &[30]),
        ("steuer2014", 12, &[19]),
        ("orf", 4, &[0]),
        ("rw2", 4, &u32::MAX.to_le_bytes()),
        ("wdp", 4, &[1]),
    ] {
        let mut b = cases.iter().find(|v| v.0 == kind).unwrap().1.clone();
        put(&mut b, offset, invalid);
        assert_eq!(read(&b).date, None, "{kind}");
    }
    for value in [
        "20240230T123456Z",
        "20240229",
        "20240229T123456Z extra",
        "20240229T123460Z",
    ] {
        let b = format!("BEGIN:VCALENDAR\nDTSTART:{value}\nEND:VCALENDAR\n");
        assert_eq!(read(b.as_bytes()).date, None);
    }
    let m =
        read(b"BEGIN:VCALENDAR\r\nDTSTART;TZID=Europe/Rome:20240229T123456\r\nEND:VCALENDAR\r\n");
    assert_eq!(m.date.as_deref(), Some(WALL));
    assert_eq!(m.unix_seconds, None);
}

#[test]
fn reject_invalid_bounds_forged_labels_and_device_names() {
    let cases = names();
    for (kind, offset, invalid) in [
        ("exe", 532, &u32::MAX.to_le_bytes()[..]),
        ("exe", 584, &[0; 4]),
        ("exe", 392, &u32::MAX.to_le_bytes()),
        ("exe", 608, &[0xff; 2]),
        ("d2s", 20, b"COM1\0"),
        ("exs", 16, b"nope"),
        ("lzh", 1, b"\0"),
        ("nds", 12, b"NTRJ"),
        ("par2", 8, &[0xff; 8]),
        ("pf", 16, &[0, 0xd8]),
        ("pzh", 2510, &[b'X'; 512]),
        ("qbb", 42, &[0xff; 2]),
        ("r3d", 67, b"../"),
        ("rpm", 6, &[0xff; 2]),
        ("wld", 26, &[0xff; 4]),
        ("mov", 8, b"isom"),
        ("mft", 6, &[0xff; 2]),
        ("extdir", 18, &[0]),
        ("ext", 32, &[0; 4]),
        ("fat", 43, &[0]),
        ("ts", 188, &[0]),
        ("m2ts", 196, &[0]),
    ] {
        let mut b = cases.iter().find(|v| v.0 == kind).unwrap().1.clone();
        put(&mut b, offset, invalid);
        assert_eq!(read(&b).suggested_name, None, "{kind} offset {offset}");
    }
    assert_eq!(
        read(&pe("..\\..\\Pictures\\map.exe"))
            .suggested_name
            .as_deref(),
        Some("Pictures_map")
    );
    assert_eq!(read(&pe("NUL.exe")).suggested_name, None);
    assert_eq!(
        read(b"<html><!--<title>Bad</title>--><title>Good</title></html>")
            .suggested_name
            .as_deref(),
        Some("Good")
    );
    assert_eq!(
        read(b"<html><script><title>Bad</title></script>").suggested_name,
        None
    );
    assert_eq!(
        read(b"<html><body><title>Bad</title></body>").suggested_name,
        None
    );
    assert_eq!(read(b"<html><title>Unfinished").suggested_name, None);
}

#[test]
fn xml_titles_must_be_text_under_the_expected_parent() {
    let document = |body: &str| {
        format!(
            "<?xml version=\"1.0\"?><office:document xmlns:office=\"urn:test\" xmlns:dc=\"urn:test\">{body}</office:document>"
        )
    };
    for body in [
        "<!--<office:meta><dc:title>Ignore</dc:title></office:meta>-->",
        "<office:body><dc:title>Ignore</dc:title></office:body>",
        "<office:meta><dc:title><label>Nested</label></dc:title></office:meta>",
        "<office:meta><dc:title>&unknown;</dc:title></office:meta>",
    ] {
        assert_eq!(read(document(body).as_bytes()).suggested_name, None);
    }
    let valid = document("<office:meta><dc:title>Summer &amp; Winter</dc:title></office:meta>");
    assert_eq!(
        read(valid.as_bytes()).suggested_name.as_deref(),
        Some("Summer_Winter")
    );
    let getrs = wide(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?><!--GETRSFileHeaderSize=0x00000800--><root><!--<filename>Wrong</filename>--><filename>Right</filename></root>",
    );
    assert_eq!(read(&getrs).suggested_name.as_deref(), Some("Right"));
}

#[path = "metadata_callbacks/additional.rs"]
mod additional;
