use rescue::{Cancel, Integrity, Options, identify};
use std::{fs, io};

const GIF: &[u8] = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\
    \0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;";

#[test]
fn raw_bytes_at_zero_without_segment_or_embedded_discovery() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("image.E01");
    fs::create_dir(path.with_extension("E02"))?;
    let opts = Options::default();
    let cancel = Cancel::default();
    let bytes = [GIF, b"trailing"].concat();
    fs::write(&path, &bytes)?;
    let id = identify(&path, &opts, &cancel)?.unwrap();
    assert_eq!(id.extension, "gif");
    assert_eq!(id.family, "gif");
    assert_eq!(id.size, GIF.len() as u64);
    assert_eq!(id.file_size, bytes.len() as u64);
    assert_eq!(id.integrity, Integrity::Structural);
    assert_eq!(fs::read(&path)?, bytes);
    fs::write(&path, [b"other".as_slice(), GIF].concat())?;
    assert_eq!(identify(&path, &opts, &cancel)?, None);
    fs::write(&path, [])?;
    assert_eq!(identify(&path, &opts, &cancel)?, None);
    assert!(identify(temp.path(), &opts, &cancel).is_err());
    cancel.cancel();
    assert!(identify(&path, &opts, &cancel).is_err());
    Ok(())
}

#[test]
fn filters_custom_signatures_and_partial_limits() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("file");
    fs::write(&path, GIF)?;
    let sig = temp.path().join("custom.sig");
    fs::write(&sig, "testformat 1 \"IF89a\"\n")?;
    let cancel = Cancel::default();
    let mut opts = Options {
        signature_file: Some(sig.clone()),
        ..Default::default()
    };
    assert_eq!(identify(&path, &opts, &cancel)?.unwrap().extension, "gif");
    opts.formats = vec!["testformat".into()];
    let id = identify(&path, &opts, &cancel)?.unwrap();
    assert_eq!(id.extension, "testformat");
    assert_eq!(id.integrity, Integrity::Estimated);
    opts.formats = vec!["png".into(), "tga".into()];
    assert_eq!(identify(&path, &opts, &cancel)?, None);
    opts.formats = vec!["tga".into()];
    assert_eq!(identify(&path, &opts, &cancel)?, None);
    opts.formats = vec!["unknownformat".into()];
    assert!(identify(&path, &opts, &cancel).is_err());
    opts.formats = vec!["gif".into()];
    opts.max_file_size = GIF.len() as u64 - 1;
    assert_eq!(identify(&path, &opts, &cancel)?, None);
    opts.partial = true;
    let id = identify(&path, &opts, &cancel)?.unwrap();
    assert_eq!(id.integrity, Integrity::Partial);
    assert_eq!(id.size, opts.max_file_size);
    assert_eq!(id.file_size, GIF.len() as u64);
    opts.max_file_size = 0;
    assert!(identify(&path, &opts, &cancel).is_err());
    Ok(())
}

#[test]
fn tga_and_extended_subtypes() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("file");
    let cancel = Cancel::default();
    let mut opts = Options::default();
    let mut tga = vec![0; 12];
    tga[2] = 10;
    tga.extend([2, 0, 1, 0, 24, 0, 0x81, 1, 2, 3]);
    tga.extend([0; 8]);
    tga.extend(b"TRUEVISION-XFILE.\0");
    fs::write(&path, &tga)?;
    for formats in [vec![], vec!["tga".into()], vec!["tga".into(), "gif".into()]] {
        opts.formats = formats;
        let id = identify(&path, &opts, &cancel)?.unwrap();
        assert_eq!(id.extension, "tga");
        assert_eq!(id.size, tga.len() as u64);
    }
    opts.formats = vec!["gif".into()];
    assert_eq!(identify(&path, &opts, &cancel)?, None);
    fs::write(&path, b"RIFX\x00\x00\x00\x0cEgg!LIST\x00\x00\x00\x00")?;
    opts.formats = vec!["riff".into()];
    assert_eq!(identify(&path, &opts, &cancel)?, None);
    opts.extended = true;
    let id = identify(&path, &opts, &cancel)?.unwrap();
    assert_eq!(id.family, "riff");
    assert_eq!(id.extension, "aep");
    Ok(())
}

#[test]
fn tree_recognizes_relative_paths_reuses_rules_and_ignores_links() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("records");
    fs::create_dir_all(root.join("nested"))?;
    fs::write(root.join("nested/photo.dat"), GIF)?;
    fs::write(root.join("unknown"), b"")?;
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&root, root.join("loop"))?;
        std::os::unix::fs::symlink(root.join("nested/photo.dat"), root.join("link"))?;
    }
    let opts = Options {
        formats: vec!["gif".into()],
        ..Options::default()
    };
    let cancel = Cancel::default();
    let mut files = std::collections::BTreeMap::new();
    let n = rescue::identify_tree(&root, &opts, &cancel, |path, kind| {
        files.insert(path.to_owned(), kind.map(|v| v.extension));
        Ok(())
    })?;
    assert_eq!(n, 2);
    assert_eq!(
        files[std::path::Path::new("nested/photo.dat")].as_deref(),
        Some("gif")
    );
    assert_eq!(files[std::path::Path::new("unknown")], None);
    let short = Options {
        max_files: 1,
        ..opts
    };
    assert!(rescue::identify_tree(&root, &short, &cancel, |_, _| Ok(())).is_err());
    cancel.cancel();
    assert!(rescue::identify_tree(&root, &short, &cancel, |_, _| Ok(())).is_err());
    Ok(())
}
