use rescue::{Cancel, Event, Integrity, Options, run, verify};
use std::{fs, io};

#[test]
fn custom_signature_in_next_chunk_and_nonzero_start() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let d = root.path();
    let sig = d.join("photorec.sig");
    let image = d.join("raw.img");
    fs::write(&sig, "# User-defined header\nabc 0x4 \"hi\",0x0102\n")?;
    fs::write(&image, b"...0123hi\x01\x02payload")?;
    let opts = Options {
        offset: 3,
        threads: 3,
        chunk_size: 2,
        signature_file: Some(sig.clone()),
        formats: vec!["abc".into()],
        ..Options::default()
    };
    let out = d.join("recovery");
    let stats = run(&image, Some(&out), &opts, &Cancel::default(), |e| {
        if let Event::Found(f) = e {
            assert_eq!(f.offset, 3);
            assert_eq!(f.size, 15);
            assert_eq!(f.integrity, Integrity::Estimated)
        }
    })?;
    assert_eq!(stats.files, 1);
    assert!(verify(&out)?.ok());
    fs::write(sig, "bad/dir 0 0xf0")?;
    assert!(run(&image, None, &opts, &Cancel::default(), |_| {}).is_err());
    Ok(())
}

#[test]
fn qoi_and_midi_stop_at_structural_end() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let image = root.path().join("image");
    let qoi = b"qoif\0\0\0\x01\0\0\0\x01\x03\0\xfe\x11\x22\x33\0\0\0\0\0\0\0\x01";
    let midi = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk\0\0\0\x04\0\xff/\0";
    fs::write(&image, [qoi.as_slice(), midi.as_slice(), b"tail"].concat())?;
    let mut extents = vec![];
    run(&image, None, &Options::default(), &Cancel::default(), |e| {
        if let Event::Found(f) = e {
            extents.push((f.offset, f.size, f.extension))
        }
    })?;
    assert_eq!(
        extents,
        [(0, 26, "qoi".to_owned()), (26, 26, "mid".to_owned())]
    );
    Ok(())
}
