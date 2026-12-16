//! Synthetic fixtures shared by offline and upstream comparisons.
use rescue::{Cancel, Event, Integrity, Options, identify, run};
use std::{fs, io, path::Path, process::Command};

const BLOCK: usize = 65536;
const RULES: &[u8] = b"# custom rules\r\n\
    qlate 4 \"LATER-MATCH\"\n\
    qshort 0 \"AB\"\n\
    qfirst 0 \"ABCD\"\n\
    qduplicate 0 \"ABCD\"\n\
    qesc\t0X9,\"esc\\b\\n\\r\\t\\0\\\"\\\\\\q\",'\\b'\r\n\
    qraw 2\"raw\xff#\",'\x80','''\n\
    qline 0 \"new\nline\"'!'\n\
    qjoin 0 0xAA0xBb\"mix\" \r 0X0081\n\
    qimplicit \"implicit\"\n\
    qend 65531 0xdeAdBeEf";
const CASES: &[(&str, usize, &[u8])] = &[
    ("qfirst", 0, b"ABCDLATER-MATCH"),
    ("qshort", 0, b"AB"),
    ("qlate", 4, b"LATER-MATCH"),
    ("qesc", 9, b"esc\x08\n\r\t\0\"\\q\x08"),
    ("qraw", 2, b"raw\xff#\x80'"),
    ("qline", 0, b"new\nline!"),
    ("qjoin", 0, b"\xaa\xbbmix\0\x81"),
    ("qimplicit", 0, b"implicit"),
    ("qend", 65531, b"\xde\xad\xbe\xef"),
];

fn reference(dir: &Path, tool: &str, args: &[&str]) -> io::Result<String> {
    let bin = std::env::var_os("REFERENCE_BIN").expect("set REFERENCE_BIN to TestDisk build/src");
    let result = Command::new(Path::new(&bin).join(tool).canonicalize()?)
        .current_dir(dir)
        .env("HOME", dir)
        .env("USERPROFILE", dir)
        .env("HOMEPATH", dir)
        .env("TERM", "dumb")
        .env("LC_ALL", "C")
        .args(args)
        .output()?;
    assert!(result.status.success(), "{tool}: {result:?}");
    Ok(String::from_utf8_lossy(&result.stdout).into_owned())
}

fn exercise(compare: bool) -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let rules = dir.join("photorec.sig");
    fs::write(&rules, RULES)?;
    let options = Options {
        signature_file: Some(rules),
        formats: vec!["custom".into()],
        chunk_size: 30001,
        threads: 2,
        ..Options::default()
    };
    let cancel = Cancel::default();
    let mut disk = vec![];
    for &(label, offset, magic) in CASES {
        let mut data = vec![0xcc; BLOCK];
        data[offset..offset + magic.len()].copy_from_slice(magic);
        disk.extend_from_slice(&data);
        for expected in [Some(label), None] {
            if expected.is_none() {
                data[offset] ^= 1;
                // Also rule out the later, independent pattern in the first sample.
                if label == "qfirst" {
                    data[4] ^= 1;
                }
            }
            let sample = dir.join("sample");
            fs::write(&sample, &data)?;
            let id = identify(&sample, &options, &cancel)?;
            assert_eq!(
                id.as_ref().map(|i| i.extension.as_str()),
                expected,
                "{label}"
            );
            if compare {
                let result = reference(dir, "fidentify", &["+custom", "sample"])?;
                assert_eq!(
                    result.trim(),
                    format!("sample: {}", expected.unwrap_or("unknown"))
                );
            }
        }
    }
    let image = dir.join("test.img");
    let out = dir.join("rust");
    fs::write(&image, &disk)?;
    let mut files = vec![];
    run(&image, Some(&out), &options, &cancel, |event| {
        if let Event::Found(f) = event {
            files.push(f);
        }
    })?;
    assert_eq!(files.len(), CASES.len());
    if compare {
        reference(
            dir,
            "photorec",
            &[
                "/d",
                "saved",
                "/cmd",
                "test.img",
                "partition_none,fileopt,everything,disable,custom,enable,search",
            ],
        )?;
        let mut count = 0;
        for entry in fs::read_dir(dir.join("saved.1"))? {
            if entry?.file_name() != "report.xml" {
                count += 1;
            }
        }
        assert_eq!(count, files.len(), "different number of outputs");
    }
    for (n, f) in files.into_iter().enumerate() {
        assert_eq!(f.offset, (n * BLOCK) as u64);
        assert_eq!(f.extension, CASES[n].0);
        assert_eq!(f.integrity, Integrity::Estimated);
        let bytes = fs::read(out.join(f.filename.unwrap()))?;
        assert_eq!(bytes.len(), BLOCK);
        assert!(bytes == disk[n * BLOCK..(n + 1) * BLOCK]);
        if compare {
            let path = dir.join(format!("saved.1/f{:07}.{}", f.offset / 512, f.extension));
            assert!(path.is_file(), "missing {}", path.display());
            assert!(
                bytes == fs::read(path)?,
                "bytes differed for {}",
                f.extension
            );
        }
    }
    Ok(())
}

#[test]
fn custom_parser_and_precedence() -> io::Result<()> {
    exercise(false)
}

#[test]
#[ignore = "requires upstream fidentify and photorec in REFERENCE_BIN"]
fn compare_upstream_custom_signatures() -> io::Result<()> {
    exercise(true)
}

#[test]
fn explicit_selection_and_literal_custom_key() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let rules = dir.path().join("photorec.sig");
    let image = dir.path().join("sample");
    fs::write(&image, b"unique marker")?;
    fs::write(&rules, "custom 0 \"other\"\nQdemo 0 \"unique\"\n")?;
    let mut opts = Options {
        formats: vec!["custom".into()],
        ..Options::default()
    };
    let cancel = Cancel::default();
    assert!(identify(&image, &opts, &cancel).is_err());
    opts.signature_file = Some(rules.clone());
    assert!(identify(&image, &opts, &cancel)?.is_none());
    opts.formats = vec!["qdemo".into()];
    assert_eq!(
        identify(&image, &opts, &cancel)?.unwrap().extension,
        "qdemo"
    );
    fs::write(&rules, "Qdemo 0 \"unique\"\nPNG 0 \"other\"\n")?;
    let err = identify(&image, &opts, &cancel).unwrap_err();
    assert!(err.to_string().contains("conflicts"));
    Ok(())
}
