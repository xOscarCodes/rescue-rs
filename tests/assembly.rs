use rescue::{
    Cancel, Fragment, Integrity,
    assembly::{Checks, assemble},
};
use sha2::{Digest, Sha256};
use std::{fs, io};

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn part(offset: u64, size: u64) -> Fragment {
    Fragment { offset, size }
}

#[test]
fn scattered_ranges_and_ambiguous_orders() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let src = d.path().join("drive");
    let dst = d.path().join("out");
    let data = b"ab_gapcd_ef_gh_ij_ab";
    fs::write(&src, data)?;
    let runs = [part(0, 2), part(6, 2), part(9, 2), part(12, 2), part(15, 2)];
    let hash = digest(b"efijghcdab");
    let checks = Checks {
        sha256: Some(&hash),
        reorder: true,
        ..Checks::default()
    };
    let cancel = Cancel::default();
    let r = assemble(&src, &dst, &runs, checks, &cancel)?;
    assert_eq!(
        r.fragments,
        vec![part(9, 2), part(15, 2), part(12, 2), part(6, 2), part(0, 2)]
    );
    assert_eq!(r.orders_checked, 120);
    assert_eq!(r.sha256, hash);
    assert!(r.digest_matched);
    assert_eq!(fs::read(&dst)?, b"efijghcdab");
    assert!(assemble(&src, &dst, &runs, Checks::default(), &cancel).is_err());
    assert_eq!(fs::read(&dst)?, b"efijghcdab");
    let repeat = [part(0, 2), part(18, 2)];
    let error = assemble(
        &src,
        &d.path().join("ambiguous"),
        &repeat,
        Checks {
            sha256: Some(&digest(b"abab")),
            ..checks
        },
        &cancel,
    )
    .unwrap_err();
    assert!(error.to_string().contains("multiple"));
    assert_eq!(fs::read(&src)?, data);
    Ok(())
}

#[test]
fn arbitrary_map_length_and_protected_outputs() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let src = d.path().join("in");
    let dst = d.path().join("out");
    let input: Vec<_> = (0..2000).map(|i| (i % 251) as u8).collect();
    fs::write(&src, &input)?;
    let runs: Vec<_> = (0..2000).rev().map(|i| part(i, 1)).collect();
    let cancel = Cancel::default();
    for bad in [
        &[][..],
        &[part(1, 4), part(2, 1)],
        &[part(u64::MAX, 2)],
        &[part(0, 0)],
        &[part(0, u64::MAX)],
    ] {
        assert!(assemble(&src, &dst, bad, Checks::default(), &cancel).is_err());
    }
    let bad_hash = digest(b"no");
    for checks in [
        Checks {
            reorder: true,
            sha256: Some(&bad_hash),
            format: None,
        },
        Checks {
            reorder: false,
            sha256: Some(&bad_hash),
            format: None,
        },
        Checks {
            reorder: false,
            sha256: None,
            format: Some("zip"),
        },
    ] {
        assert!(assemble(&src, &dst, &runs, checks, &cancel).is_err());
    }
    let stopped = Cancel::default();
    stopped.cancel();
    assert!(assemble(&src, &dst, &runs, Checks::default(), &stopped).is_err());
    assert_eq!(fs::read_dir(d.path())?.count(), 1);
    let report = assemble(&src, &dst, &runs, Checks::default(), &cancel)?;
    assert_eq!(report.orders_checked, 1);
    assert_eq!(fs::read(&dst)?, input.into_iter().rev().collect::<Vec<_>>());
    Ok(())
}

#[test]
fn format_validation_reads_across_discontiguous_ranges() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let src = d.path().join("src");
    let dst = d.path().join("out");
    // Split inside the QOI signature and before the terminator.
    let payload = b"qoif\0\0\0\x01\0\0\0\x01\x03\0\xfe\x11\x22\x33\0\0\0\0\0\0\0\x01";
    let mut raw = vec![0x55; 1200];
    raw[10..26].copy_from_slice(&payload[2..18]);
    raw[1000..1002].copy_from_slice(&payload[..2]);
    raw[40..48].copy_from_slice(&payload[18..]);
    fs::write(&src, raw)?;
    let checks = Checks {
        format: Some("qoi"),
        sha256: None,
        reorder: true,
    };
    let report = assemble(
        &src,
        &dst,
        &[part(10, 16), part(40, 8), part(1000, 2)],
        checks,
        &Cancel::default(),
    )?;
    assert_eq!(report.integrity, Some(Integrity::Structural));
    assert_eq!(report.orders_checked, 6);
    assert_eq!(fs::read(dst)?, payload);
    Ok(())
}
