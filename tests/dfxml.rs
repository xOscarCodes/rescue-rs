use quick_xml::{Reader, events::Event};
use rescue::{Cancel, Options, dfxml, run, verify};
use sha2::{Digest, Sha256};
use std::{fs, io, path::Path};

const GIF: &[u8] = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\
    \0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;";

fn recover(dir: &Path, bytes: &[u8]) -> io::Result<()> {
    let path = dir.join("input.dd");
    fs::write(&path, bytes)?;
    let opts = Options {
        formats: vec!["gif".into()],
        offset: 4,
        ..Default::default()
    };
    run(
        &path,
        Some(&dir.join("files")),
        &opts,
        &Cancel::default(),
        |_| {},
    )?;
    Ok(())
}

// Parse offsets independently of XML spacing or attribute order.
fn ranges(xml: &str) -> Vec<(u64, u64, u64)> {
    let mut reader = Reader::from_str(xml);
    let mut runs = Vec::new();
    let mut closed = false;
    loop {
        match reader.read_event().unwrap() {
            Event::Empty(node) if node.name().0 == "byte_run" => {
                let attr = |key: &str| -> u64 {
                    let field = node.try_get_attribute(key).unwrap().unwrap();
                    field.value.parse().unwrap()
                };
                assert_eq!(attr("offset"), attr("file_offset"));
                runs.push((attr("offset"), attr("img_offset"), attr("len")));
            }
            Event::End(node) if node.name().0 == "dfxml" => closed = true,
            Event::Eof => break,
            _ => {}
        }
    }
    assert!(closed);
    runs
}

#[test]
fn exports_two_contiguous_files_and_verified_hashes() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let data = [b"magic".as_slice(), GIF, GIF, b"end"].concat();
    recover(tmp.path(), &data)?;
    let dir = tmp.path().join("files");
    let out = tmp.path().join("report.xml");
    assert_eq!(dfxml(&dir, &out, &Cancel::default())?, 2);
    let xml = fs::read_to_string(out)?;
    let size = GIF.len() as u64;
    assert_eq!(
        ranges(&xml),
        [
            (0, 4, data.len() as u64 - 4),
            (0, 5, size),
            (0, 5 + size, size)
        ]
    );
    assert_eq!(xml.matches("<fileobject>").count(), 2);
    assert!(xml.contains("<filename>f0000000000000005.gif</filename>"));
    assert_eq!(
        xml.matches(&format!("<filesize>{size}</filesize>")).count(),
        2
    );
    let digest = format!(
        r#"<hashdigest type="sha256">{:x}</hashdigest>"#,
        Sha256::digest(GIF)
    );
    assert_eq!(xml.matches(&digest).count(), 2);
    assert!(!xml.contains("mtime"));
    assert!(verify(&dir)?.ok());
    Ok(())
}

#[test]
fn reordered_fragments_reconstruct_exact_bytes() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("files");
    fs::create_dir(&dir)?;
    // Simulate a 4 GiB prefix without allocating it. The last fragment lies
    // physically before the middle one. Its length is not block aligned.
    let base = 1u64 << 32;
    let image: Vec<u8> = (0..2048).map(|i| (i / 512) as u8).collect();
    let data = [&image[..512], &image[1536..], &image[512..531]].concat();
    let name = format!("f{base:016x}.fragmented.png");
    fs::write(dir.join(&name), &data)?;
    let row = serde_json::json!({
        "offset": base, "size": data.len(), "filename": name, "extension": "png",
        "integrity": "checksum", "sha256": format!("{:x}", Sha256::digest(&data)),
        "fragments": [{"offset":base,"size":512},{"offset":base+1536,"size":512},
                      {"offset":base+512,"size":19}]
    });
    fs::write(dir.join("manifest.jsonl"), format!("{row}\n"))?;
    let stats = rescue::Stats {
        total: 2048,
        scanned: 2048,
        range_offset: base,
        files: 1,
        candidates: 1,
        bytes: data.len() as u64,
        fragmented: 1,
        fragment_block_size: 512,
        ..Default::default()
    };
    fs::write(dir.join("summary.json"), serde_json::to_vec(&stats)?)?;
    let out = tmp.path().join("report.xml");
    assert_eq!(dfxml(&dir, &out, &Cancel::default())?, 1);
    let runs = ranges(&fs::read_to_string(out)?);
    assert_eq!(runs[0], (0, base, 2048));
    let mut restored = vec![];
    for &(offset, source, size) in &runs[1..] {
        assert_eq!(offset, restored.len() as u64);
        restored
            .extend_from_slice(&image[(source - base) as usize..(source - base + size) as usize]);
    }
    assert_eq!(restored, data);
    Ok(())
}

#[test]
fn failed_verification_or_unsafe_destination_never_publishes() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    recover(tmp.path(), &[b"head".as_slice(), GIF].concat())?;
    let dir = tmp.path().join("files");
    let out = tmp.path().join("out.xml");
    let export = || dfxml(&dir, &out, &Cancel::default());
    assert!(dfxml(&dir, &dir.join("report.xml"), &Cancel::default()).is_err());
    assert!(verify(&dir)?.ok());
    let stop = Cancel::default();
    stop.cancel();
    assert_eq!(
        dfxml(&dir, &out, &stop).unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
    assert!(!out.exists());
    fs::write(&out, b"keep")?;
    assert!(export().is_err());
    assert_eq!(fs::read(&out)?, b"keep");
    fs::remove_file(&out)?;
    let extra = dir.join("extra");
    fs::write(&extra, b"extra")?;
    assert!(export().is_err());
    assert!(!out.exists());
    fs::remove_file(extra)?;
    let file = dir.join("f0000000000000004.gif");
    fs::write(&file, vec![0; GIF.len()])?;
    assert!(export().is_err());
    assert!(!out.exists());
    fs::write(file, GIF)?;
    fs::remove_file(dir.join("summary.json"))?;
    assert!(export().is_err());
    assert!(!out.exists());
    Ok(())
}

#[test]
fn empty_verified_directory_exports_no_objects() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    recover(tmp.path(), b"nothing")?;
    let out = tmp.path().join("result.xml");
    assert_eq!(
        dfxml(&tmp.path().join("files"), &out, &Cancel::default())?,
        0
    );
    let xml = fs::read_to_string(out)?;
    assert_eq!(ranges(&xml), [(0, 4, 3)]);
    assert!(!xml.contains("<fileobject>"));
    Ok(())
}
