//! Synthetic mixed images. Each case supplies its own expected size, suffix
//! and extra fields. Only the registration bytes come from the C inventory.
use rescue::{Cancel, Event, Integrity, photorec_cmd, run};
use serde::Deserialize;
use std::{collections::BTreeSet, fs, path::PathBuf, process::Command};

#[derive(Deserialize)]
struct Registration {
    hint: &'static str,
    offset: usize,
    hex: &'static str,
}

struct Case {
    hint: &'static str,
    suffix: &'static str,
    stop: usize,
    bytes: Vec<u8>,
}

impl Case {
    fn at(mut self, at: usize, bytes: impl AsRef<[u8]>) -> Self {
        let bytes = bytes.as_ref();
        let end = at + bytes.len();
        self.bytes.resize(self.bytes.len().max(end), 0);
        self.bytes[at..end].copy_from_slice(bytes);
        self
    }
    fn le(self, at: usize, value: u32) -> Self {
        self.at(at, value.to_le_bytes())
    }
    fn be(self, at: usize, value: u32) -> Self {
        self.at(at, value.to_be_bytes())
    }
    fn suffix(mut self, name: &'static str) -> Self {
        self.suffix = name;
        self
    }
}

const REJECT: usize = 0;
const NEXT: usize = usize::MAX;

fn cases(block: usize) -> Vec<Case> {
    let registry: Vec<Registration> =
        serde_json::from_str(include_str!("../src/signatures.json")).unwrap();
    let variant = |hint: &'static str, index, stop| {
        let r = registry
            .iter()
            .filter(|r| r.hint == hint)
            .nth(index)
            .unwrap();
        let magic: Vec<u8> = (0..r.hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&r.hex[i..i + 2], 16).unwrap())
            .collect();
        Case {
            hint,
            suffix: hint,
            stop,
            bytes: Vec::new(),
        }
        .at(r.offset, magic)
    };
    let c = |hint, stop| variant(hint, 0, stop);
    let mut cases = vec![
        c("fit", 512).at(0, [12]).le(4, 500),
        c("fit", 513).at(0, [14]).le(4, 497),
        c("fit", REJECT).at(0, [11]).le(4, 497),
        c("journal", 1025).le(88, 272).le(96, 753),
        c("journal", REJECT).le(88, 271),
        c("mdp", 1024).le(12, 104).le(16, 900),
        c("mrw", 513)
            .be(4, 121)
            .at(8, b"\0PRD")
            .at(24, [0, 16, 0, 16])
            .at(32, [12]),
        c("pst", 512).at(10, [14]).le(168, 512),
        c("pst", 513).at(10, [23]).le(184, 513),
        c("pst", REJECT).at(10, [23]).le(184, 512),
        variant("pst", 1, 1025).le(124, 1025).suffix("dbx"),
        variant("pst", 2, NEXT).suffix("wab"),
        c("ra", 1025).at(4, [0, 3, 0, 17]).be(18, 1000),
        c("ra", 2049)
            .at(4, [0, 4])
            .at(8, b".ra4")
            .be(12, 2000)
            .at(19, [9]),
        c("ra", REJECT).at(4, [0, 4]).at(8, b".ra5"),
        c("wad", NEXT).le(4, 1).le(8, 12),
        variant("wad", 1, NEXT).le(4, 1).le(8, 1024),
        c("wad", REJECT).le(8, 1024),
        c("wim", 1025)
            .le(8, 208)
            .le(48, 100)
            .le(56, 208)
            .le(124, 513)
            .le(132, 512)
            .at(131, [0x80]),
        c("wim", REJECT)
            .le(8, 208)
            .le(48, 100)
            .at(56, u64::MAX.to_le_bytes()),
        c("wmf", 534).le(28, 256).at(32, [1]),
        variant("wmf", 1, 512).le(6, 256).at(10, [1]),
        variant("wmf", 1, REJECT).le(6, 256).at(10, [1]).le(12, 256),
        c("vdi", 1536)
            .le(68, 0x10001)
            .le(76, 2)
            .le(344, 512)
            .le(376, 512)
            .le(384, 2),
        c("vdi", NEXT).le(68, 0x10001).le(76, 1).le(344, 4096),
        c("vdi", REJECT)
            .le(68, 0x10001)
            .le(76, 2)
            .le(344, 512)
            .le(376, u32::MAX)
            .le(384, u32::MAX),
        c("h5", 513).at(13, [8]).le(40, 513),
        c("h5", 1024).at(8, [1]).at(13, [8]).le(44, 1024),
        c("h5", NEXT).at(13, [4]),
        c("h5", REJECT).at(8, [3]).at(13, [8]),
        c("dst", 515).at(0, b"LA:").at(23, b"      1\rCO:"),
        c("dst", REJECT).at(0, b"LA:").at(23, b"       \rCO:"),
        c("lnk", 514).le(20, 0x84).at(76, 216u16.to_le_bytes()),
        c("lnk", 1025)
            .le(20, 3)
            .at(76, [7])
            .le(85, 100)
            .le(185, 836),
        c("lnk", REJECT).le(20, 2).le(76, u32::MAX),
        c("ab", 513).at(2, [10]).be(4, 504),
        c("ab", 512)
            .at(2, [26])
            .be(4, 8)
            .at(8, b"LJX\0")
            .be(12, 495),
        c("ab", REJECT).at(2, [10]).be(4, 7),
        c("abr", 513).be(12, 484),
        c("abr", REJECT).be(12, 483),
        c("blend", 513)
            .at(7, b"_v310DATA")
            .le(16, 460)
            .at(492, b"ENDB"),
        c("blend", 1025)
            .at(7, b"-V310DATA")
            .be(16, 964)
            .at(1000, b"ENDB"),
        c("blend", REJECT).at(7, b"Xv310"),
        c("emf", 513)
            .le(0, 1)
            .le(4, 88)
            .le(48, 512)
            .le(88, 5)
            .le(92, 416)
            .le(504, 14)
            .le(508, 20),
        c("emf", REJECT)
            .le(0, 1)
            .le(4, 88)
            .le(48, 512)
            .le(88, 14)
            .le(92, 13),
        c("evt", 513).le(48, 456).at(52, b"LfLe"),
        c("evt", 512).le(48, 455).at(52, [0x11; 4]),
        c("evt", REJECT).le(48, 7),
        c("oci", 513).at(56, b"ODAT").le(60, 440),
        c("oci", REJECT).at(56, b"ODat"),
        c("psp", 513).at(32, [4]).at(36, b"~BK\0").le(42, 456),
        c("psp", NEXT).at(32, [3]).at(36, b"~BK\0"),
        c("psp", REJECT).at(32, [4]),
        c("1cd", 8192).le(12, 2),
        c("1cd", REJECT),
        c("3ds", 513).at(0, b"MM").le(2, 513).at(16, b"=="),
        c("3ds", REJECT).at(0, b"MM").le(2, 18).at(16, b"=="),
        c("aseprite", 1536)
            .le(0, 1536)
            .at(6, b"\x01\0\x01\0\x02\0\x20"),
        c("aseprite", REJECT)
            .le(0, 1536)
            .at(6, b"\x01\0\x01\0\x02\0\x20")
            .le(24, 1),
        c("bin", 4097).le(2, 4097),
        c("chm", 512).le(104, 512).le(108, 1),
        c("d2s", 1024).le(8, 1024),
        c("dat", NEXT),
        variant("dat", 1, 2049).le(28, 2049),
        variant("dat", 2, NEXT).at(48, b"BrowserVisit"),
        variant("dat", 3, REJECT),
        variant("dat", 3, NEXT).at(54, b"BrowserVisit"),
        c("dex", 1025).at(4, b"039").le(32, 1025).le(36, 40),
        c("dex", REJECT).at(4, b"039").le(32, 112).le(36, 112),
        c("evtx", 69632).at(32, b"\x80\0\0\0\x01\0\x03\0\0\x10\x01"),
        c("evtx", REJECT).at(32, b"\x80\0\0\0\x02\0\x03\0\0\x10\x01"),
        c("flp", 1024).at(14, b"FLdt").le(18, 1002),
        c("flp", REJECT).at(14, b"FLdt"),
        c("fm", 12834).le(9, 1),
        c("fm", REJECT).at(9, u64::MAX.to_le_bytes()),
        c("fxp", 512).be(4, 512).at(8, b"FPCh"),
        c("gct", 2416),
        c("gi", 1044).le(12, 1024),
        c("hdr", 1025).at(7, [1]).le(20, 1025),
        c("hdr", NEXT).at(7, [1]).le(20, 512).suffix("cab"),
        c("hdr", 1).at(7, [1]),
        c("icc", 1024).be(0, 1024).be(128, u32::MAX),
        c("icc", REJECT).be(0, 1024).at(127, [1]),
        c("ifo", 2048),
        variant("ifo", 1, 4096).be(28, 1),
        c("itu", 2049).le(8, 2049),
        c("key", 32),
        c("lxo", 512).be(4, 504).at(8, b"LXO"),
        c("lxo", 513).be(4, 505).at(8, b"LWO").suffix("lwo"),
        c("lxo", REJECT).be(4, 505).at(8, b"BAD"),
        c("mb", 1025).at(0, b"FOR4").be(4, 1017),
        variant("mb", 1, 2048).at(0, b"FOR4").be(4, 2040),
        variant("mb", 2, NEXT).at(0, b"FOR4").suffix("mp"),
        c("msa", 513).le(4, 513).at(19, [0x40]),
        variant("msa", 1, 512).le(4, 512).at(19, [0x40]),
        c("myo", 4097).le(0, 4096),
        c("one", 1024).le(196, 1024),
        c("pa", 1025).le(12, 955),
        c("pa", REJECT).at(12, (1u64 << 41).to_le_bytes()),
        c("pf", 1536).le(12, 1536),
        c("pfx", 1025).at(0, b"\x30\x82\x03\xfd\x02\x01\x03\x30\x82"),
        c("plr", 1856),
        c("psf", 1024).be(28, 752),
        c("rx2", 513).be(4, 505).at(8, b"REX2HEAD"),
        c("shp", 1026).be(24, 513).le(28, 1000),
        c("stl", 534).at(7, [b' '; 73]).le(80, 9),
        c("stl", REJECT).le(80, 9),
        c("studio", 1025).le(14, 948),
        c("veg", 1537).le(16, 1537),
        c("woff", 513).be(8, 513),
        c("woff", REJECT).be(8, 513).be(24, 512).be(28, 2),
        c("woff", REJECT).be(8, 513).be(36, u32::MAX).be(40, 514),
        c("wpd", 1025).le(4, 24).at(9, [10, 2, 1]).le(20, 1025),
        c("wpd", NEXT).le(4, 20).at(9, [10, 2, 0]),
        c("wpd", NEXT).le(4, 64).at(9, [44, 4, 1]),
        c("wpd", REJECT).le(4, 16).at(9, [10, 0, 1]),
        c("wtv", 8192).le(92, 2),
        c("xpt", 513).be(20, 513),
        c("xsv", 202772),
        c("als", NEXT).at(11, b"\x0cLiveDocument"),
        c("als", REJECT),
        c("arj", NEXT).at(2, b"\x24\0\x22\x0b\x01\x02\x10\0\x02"),
        c("arj", 513)
            .at(2, b"\x24\0\x22\x0b\x01\x02\x40\0\x02")
            .le(20, 513),
        c("arj", REJECT)
            .at(2, b"\x24\0\x22\x0b\x01\x02\x41\0\x02")
            .le(20, 513),
        c("asm", NEXT).at(16, b"2024"),
        c("asm", REJECT).at(16, b"24\n3"),
        c("axp", if block == 512 { NEXT } else { 516 }).at(
            482,
            b"<\0/\0V\0F\0N\0G\0D\0o\0c\0u\0m\0e\0n\0t\0>\0\r\0\n\0",
        ),
        c("bkf", NEXT).at(8, [52]),
        c("bkf", REJECT).at(8, [52]).at(48, [3]),
        c("cwk", NEXT).at(21, [1]),
        c("drw", NEXT).at(14, b" 123"),
        variant("drw", 1, NEXT),
        c("dxf", if block == 512 { NEXT } else { 513 }).at(509, b"\nEOF"),
        c("key", 32),
        c("dxf", 513).at(509, b"\nEOF"),
        variant("dxf", 1, if block == 512 { NEXT } else { 512 }).at(508, b"\nEOF"),
        variant("dxf", 2, 1026).at(1022, b"\nEOF"),
        variant("dxf", 3, NEXT),
        c("e01", NEXT).at(9, [1]).suffix("E01"),
        c("e01", NEXT).at(9, [105]).suffix("F05"),
        c("frm", NEXT).at(14, b" 123"),
        c("gp5", NEXT).at(21, b"4.").suffix("gp4"),
        c("gp5", NEXT).at(21, b"5."),
        c("gp5", REJECT).at(21, b"6."),
        c("njx", NEXT).at(6, b"NJStar"),
        c("ps", 512).at(507, b"%%EOF"),
        c("ps", 65538).at(65533, b"%%EOF"),
        c("ps", NEXT)
            .at(11, b"3.0 EPSF-")
            .at(507, b"%%EOF")
            .suffix("eps"),
        c("TiVo", NEXT).at(28, b"<?xml "),
        c("tph", NEXT).at(20, b" 123"),
        c("wee", NEXT).at(26, b"\nonMetaData"),
        c("amr", 523).at(6, [0x3c; 512]),
        c("amr", REJECT).at(6, [0x81]),
        c("ape", NEXT)
            .at(4, 3970u16.to_le_bytes())
            .at(10, [2])
            .le(12, 44100)
            .le(24, 99),
        c("ape", NEXT)
            .at(4, 3980u16.to_le_bytes())
            .le(8, 620)
            .at(638, [1]),
        c("ape", REJECT)
            .at(4, 3980u16.to_le_bytes())
            .le(8, u32::MAX),
        c("caf", 513).be(16, 480),
        c("caf", 1025)
            .be(16, 992)
            .at(1012, b"data")
            .at(1016, u64::MAX.to_be_bytes()),
        c("caf", REJECT).at(12, u64::MAX.to_be_bytes()),
        c("dpx", 1024).at(8, b"V1.0").be(16, 1024),
        variant("dpx", 1, 1025).at(8, b"V1.0").be(16, 1025),
        c("dpx", REJECT).at(8, b"V1.0").be(16, 767),
        c("icns", 513).be(4, 513).at(8, b"ic14").be(12, 8),
        c("icns", REJECT).be(4, 513).at(8, b"fake").be(12, 8),
        c("pcx", NEXT).at(1, [5, 1, 8]).at(64, [2]),
        c("pcx", REJECT).at(1, [5, 1, 8]).at(64, [3]),
        c("raf", NEXT).be(84, 108).be(88, 512),
        c("raf", REJECT).be(84, 107).be(88, 512),
        c("rm", NEXT).be(14, 3),
        c("rm", REJECT).be(14, 2),
        c("wv", 512usize.next_multiple_of(block) + block).le(4, 504),
        c("wv", 800usize.next_multiple_of(block) + block)
            .le(4, 504)
            .at(512, b"wvpk")
            .le(516, 56)
            .le(528, 1)
            .at(576, b"APETAGEX")
            .le(588, 64)
            .at(672, b"TAG"),
        c("wv", REJECT).le(4, 504).le(16, 1),
    ];
    for key in [
        "gp2", "hr9", "lso", "mfa", "mfg", "mobi", "mus", "prt", "pzf", "vfb", "vmg",
    ] {
        cases.push(c(key, NEXT));
    }
    let asf = |stop| {
        c("asf", stop)
            .le(16, 214)
            .le(24, 4)
            .at(
                30,
                b"\xa1\xdc\xab\x8c\x47\xa9\xcf\x11\x8e\xe4\0\xc0\x0c\x20\x53\x65",
            )
            .le(46, 56)
            .le(70, 1025)
            .at(
                86,
                b"\x91\x07\xdc\xb7\xb7\xa9\xcf\x11\x8e\xe6\0\xc0\x0c\x20\x53\x65",
            )
            .le(102, 40)
            .le(142, 24)
            .le(166, 24)
    };
    cases.push(
        asf(1025)
            .at(
                110,
                b"\x40\x9e\x69\xf8\x4d\x5b\xcf\x11\xa8\xfd\0\x80\x5f\x5c\x44\x2b",
            )
            .suffix("wma"),
    );
    cases.push(
        asf(1025)
            .at(
                110,
                b"\xc0\xef\x19\xbc\x4d\x5b\xcf\x11\xa8\xfd\0\x80\x5f\x5c\x44\x2b",
            )
            .suffix("wmv"),
    );
    cases.push(asf(REJECT).le(70, 100));
    cases.push(c("key", 32)); // Sentinel for the final open estimate.
    cases
}

type Files = Vec<(String, Vec<u8>)>;

fn compare(reference: bool) {
    for block in [512, 1024, 2048, 4096, 8192, 16384, 32768, 65536] {
        let cases = cases(block);
        let keys: BTreeSet<_> = cases.iter().map(|c| c.hint).collect();
        assert_eq!(keys.len(), 96);
        let keys = keys
            .into_iter()
            .map(|k| format!("{k},enable"))
            .collect::<Vec<_>>()
            .join(",");
        let script = format!(
            "partition_none,fileopt,everything,disable,{keys},options,paranoid_no,blocksize,{block},wholespace,search"
        );
        let stride = block.max(16384);
        let mut image = vec![0; stride];
        let mut starts = vec![];
        for c in &cases {
            let start = image.len();
            if c.stop != REJECT {
                starts.push((start, c));
            }
            let span = if c.stop == NEXT { 0 } else { c.stop };
            let width = c.bytes.len().max(span).max(stride).next_multiple_of(stride);
            image.extend(&c.bytes);
            image.resize(start + width, 0);
        }
        assert_eq!((cases.len(), starts.len()), (188, 140));
        let mut expected = Files::new();
        for (i, &(start, c)) in starts.iter().enumerate() {
            let next = starts.get(i + 1).map_or(image.len(), |&(offset, _)| offset);
            let size = c.stop.min(next - start).next_multiple_of(block);
            expected.push((c.suffix.to_owned(), image[start..start + size].to_vec()));
        }
        expected.sort();
        let check = |mut actual: Files, label: &str| {
            actual.sort();
            if actual != expected {
                let summary = |files: &Files| {
                    files
                        .iter()
                        .map(|(ext, b)| format!("{ext}/{}:{:08x}", b.len(), crc32fast::hash(b)))
                        .collect::<Vec<_>>()
                };
                let a = summary(&actual);
                let e = summary(&expected);
                let missing: Vec<_> = e.iter().filter(|v| !a.contains(v)).collect();
                let extra: Vec<_> = a.iter().filter(|v| !e.contains(v)).collect();
                panic!(
                    "{label} grid {block} returned {} files, expected {}. Missing {missing:?}, extra {extra:?}",
                    a.len(),
                    e.len()
                );
            }
        };
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let src = base.join("mixed.img");
        fs::write(&src, &image).unwrap();
        let cancel = Cancel::default();
        let opts = photorec_cmd::parse(&script)
            .unwrap()
            .with_scan_buffers(2, 33001)
            .unwrap()
            .resolve(&src, 512, &cancel)
            .unwrap();
        let out = base.join("rust");
        let mut files = Files::new();
        run(&src, Some(&out), &opts, &cancel, |event| {
            if let Event::Found(f) = event {
                assert_eq!(
                    f.integrity,
                    Integrity::Estimated,
                    "{} at {}",
                    f.extension,
                    f.offset
                );
                assert_eq!(f.offset, starts[files.len()].0 as u64);
                let name = f.filename.unwrap();
                assert!(name.contains(".estimated."));
                files.push((f.extension, fs::read(out.join(name)).unwrap()));
            }
        })
        .unwrap();
        check(files, "Rust");
        if reference {
            let exe = PathBuf::from(std::env::var_os("REFERENCE_BIN").unwrap())
                .join("photorec")
                .canonicalize()
                .unwrap();
            let result = Command::new(exe)
                .current_dir(base)
                .env("HOME", base)
                .args(["/d", "reference", "/cmd", "mixed.img", &script])
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
            let mut files = Files::new();
            for entry in fs::read_dir(base.join("reference.1")).unwrap() {
                let path = entry.unwrap().path();
                if !path.ends_with("report.xml") {
                    files.push((
                        path.extension().unwrap().to_str().unwrap().to_owned(),
                        fs::read(path).unwrap(),
                    ));
                }
            }
            check(files, "PhotoRec");
        }
        assert!(fs::read(&src).unwrap() == image);
    }
}

#[test]
fn mixed_block_estimates() {
    compare(false);
}

#[test]
#[ignore = "requires a trusted pinned PhotoRec build in REFERENCE_BIN"]
fn mixed_block_estimates_vs_photorec() {
    compare(true);
}

#[test]
fn caps_shortened_views_and_normal_mode() -> std::io::Result<()> {
    use std::io::Write;
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("caps.img");
    let cancel = Cancel::default();
    let mut opts = rescue::Options {
        alignment: Some(4096),
        paranoid_no: true,
        ..Default::default()
    };
    let scan =
        |opts: &rescue::Options| run(&src, None, opts, &cancel, |_| {}).map(|stats| stats.bytes);
    let sparse = |bytes: &[u8]| -> std::io::Result<()> {
        let mut f = fs::File::create(&src)?;
        f.write_all(bytes)?;
        f.set_len((17 << 20) + 512)
    };
    opts.formats = vec!["dpx".into()];
    sparse(b"SDPX\0\0\0\0V1.0\0\0\0\0\xff\xff\xff\xff")?;
    assert_eq!(scan(&opts)?, 10 << 20);
    opts.formats = vec!["dat".into()];
    sparse(b"Client UrlCache MMF Ver 5.2\0\xff\xff\xff\xff")?;
    assert_eq!(scan(&opts)?, 2 << 20);

    // No tables. The final WOFF validator rejects this file, whereas
    // PhotoRec's header callback accepts its declared size.
    opts.formats = vec!["woff".into()];
    sparse(b"wOFF\0\0\0\0\xff\xff\xff\xff")?;
    assert_eq!(scan(&opts)?, 16 << 20);
    opts.length = Some(2049);
    assert_eq!(scan(&opts)?, 2049);
    opts.max_file_size = 777;
    assert_eq!(scan(&opts)?, 777);
    opts.length = Some(43);
    assert_eq!(scan(&opts)?, 0);
    opts.length = Some(2049);
    opts.paranoid_no = false;
    assert_eq!(scan(&opts)?, 0);
    Ok(())
}

#[test]
fn recheck_minimum_and_defer_stream_errors() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("competing.img");
    let cancel = Cancel::default();
    let opts = rescue::Options {
        formats: vec!["wad".into(), "emf".into(), "key".into()],
        alignment: Some(512),
        paranoid_no: true,
        ..Default::default()
    };
    let scan = |bytes: &[u8]| -> std::io::Result<_> {
        fs::write(&src, bytes)?;
        let mut actual = vec![];
        run(&src, None, &opts, &cancel, |event| {
            if let Event::Found(f) = event {
                actual.push((f.offset, f.size, f.extension));
            }
        })?;
        Ok(actual)
    };
    let mut image = vec![0; 4096];
    image[..12].copy_from_slice(b"IWAD\x01\0\0\0\x01\x02\0\0");
    image[512..528].copy_from_slice(b"323382b3c4f1c6d2");
    // The accepted key cuts the WAD one byte before its directory.
    assert_eq!(scan(&image)?, vec![(512, 512, "key".to_string())]);

    // The malformed EMF record is beyond the key's start. Scanning it
    // during header discovery would incorrectly discard the candidate.
    image[..512].fill(0);
    image[0] = 1;
    image[4..8].copy_from_slice(&1024u32.to_le_bytes());
    image[40..44].copy_from_slice(b" EMF");
    image[48..52].copy_from_slice(&1024u32.to_le_bytes());
    assert_eq!(
        scan(&image)?,
        vec![(0, 512, "emf".to_string()), (512, 512, "key".to_string())]
    );
    image[512..528].fill(0);
    assert!(scan(&image)?.is_empty());
    Ok(())
}
