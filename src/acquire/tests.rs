use super::*;
use std::{
    fs,
    sync::atomic::{AtomicUsize, Ordering},
};

fn media_failure() -> io::Error {
    #[cfg(unix)]
    return io::Error::from_raw_os_error(5);
    #[cfg(windows)]
    return io::Error::from_raw_os_error(1117);
}

#[derive(Default)]
struct Damaged {
    second: AtomicUsize,
    third: AtomicUsize,
}

impl ImageSource for Damaged {
    fn read_chunk(&self, offset: u64, dst: &mut [u8]) -> io::Result<usize> {
        dst.fill(0xff); // An unsuccessful read can have modified the buffer.
        if dst.len() > 512 || offset == CHUNK as u64 {
            return Err(media_failure());
        }
        if offset == 512 {
            self.second.fetch_add(1, Ordering::Relaxed);
            return Err(media_failure());
        }
        if offset == 1024 && self.third.fetch_add(1, Ordering::Relaxed) < 2 {
            return Err(media_failure());
        }
        dst.fill(42);
        Ok(dst.len())
    }
}

#[test]
fn salvage_is_explicit_retries_sectors_and_revalidates_zeros_and_map() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let out = root.join("out");
    let fixture = root.join("source");
    let mut expected = vec![42; CHUNK + 17];
    fs::write(&fixture, &expected)?;
    let input = File::open(fixture)?;
    let header = Header::read(&input, 512)?;
    let broken = Damaged::default();
    let mut options = Options::default();
    let stop = Cancel::default();
    let result = capture(
        &broken,
        &header,
        &out,
        &options,
        &stop,
        |_, _| {},
        || Ok(()),
    );
    assert!(result.is_err());
    assert!(fs::read(out.join("image.dd"))?.is_empty());
    assert!(fs::read(out.join("bad-sectors.jsonl"))?.is_empty());
    options.salvage = true;
    options.resume = true;
    let result = capture(
        &broken,
        &header,
        &out,
        &options,
        &stop,
        |_, _| stop.cancel(),
        || Ok(()),
    );
    assert_eq!(result.unwrap_err().kind(), ErrorKind::Interrupted);
    assert_eq!(broken.second.load(Ordering::Relaxed), 3);
    assert_eq!(broken.third.load(Ordering::Relaxed), 3);
    assert!(!out.join("report.json").exists());
    expected[512..1024].fill(0);
    expected[CHUNK..].fill(0);
    // Even byte-for-byte equal source data must agree with the saved map.
    let healed = tmp.path().join("healed");
    fs::write(&healed, &expected)?;
    let cancel = Cancel::default();
    assert!(
        capture(
            &File::open(healed)?,
            &header,
            &out,
            &options,
            &cancel,
            |_, _| {},
            || Ok(())
        )
        .is_err()
    );
    assert_eq!(fs::read(out.join("image.dd"))?, expected[..CHUNK]);
    let report = capture(
        &broken,
        &header,
        &out,
        &options,
        &cancel,
        |_, _| {},
        || Ok(()),
    )?;
    assert_eq!(report.failed_sectors, 2);
    assert_eq!(fs::read(out.join("image.dd"))?, expected);
    let map = fs::read(out.join("bad-sectors.jsonl"))?;
    assert_eq!(
        map,
        b"{\"offset\":512,\"bytes\":512}\n{\"offset\":1048576,\"bytes\":17}\n"
    );
    assert_eq!(report.map_sha256, format!("{:x}", Sha256::digest(map)));
    assert_eq!(report.sha256, format!("{:x}", Sha256::digest(expected)));
    Ok(())
}

struct Reader<F>(F);

impl<F: Fn(u64, &mut [u8]) -> io::Result<usize> + Sync> ImageSource for Reader<F> {
    fn read_chunk(&self, offset: u64, dst: &mut [u8]) -> io::Result<usize> {
        (self.0)(offset, dst)
    }
}

#[test]
fn resume_checks_the_acquisition_directory_as_a_potential_mount() {
    let folder = Path::new("output/session");
    assert_eq!(output::container(folder, false), Path::new("output"));
    assert_eq!(output::container(folder, true), folder);
    assert_eq!(
        output::container(Path::new("session"), false),
        Path::new(".")
    );
}

#[test]
fn physical_reads_and_retries_are_sector_aligned() -> io::Result<()> {
    const SECTOR: usize = 4096;
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().canonicalize()?;
    let source = dir.join("fixture");
    fs::write(&source, vec![0; CHUNK + SECTOR])?;
    let header = Header::read(&File::open(source)?, SECTOR as u32)?;
    let options = Options {
        sector_size: SECTOR as u32,
        salvage: true,
        ..Options::default()
    };
    let reader = Reader(|offset: u64, dst: &mut [u8]| {
        assert!(offset.is_multiple_of(SECTOR as u64));
        assert!(dst.as_ptr().addr().is_multiple_of(SECTOR));
        assert!(dst.len().is_multiple_of(SECTOR));
        if dst.len() == CHUNK {
            return Err(media_failure());
        }
        dst.fill(7);
        Ok(dst.len())
    });
    let result = capture(
        &reader,
        &header,
        &dir.join("saved"),
        &options,
        &Cancel::default(),
        |_, _| {},
        || Ok(()),
    )?;
    assert_eq!(result.failed_sectors, 0);
    assert_eq!(
        fs::read(dir.join("saved/image.dd"))?,
        vec![7; CHUNK + SECTOR]
    );
    Ok(())
}

#[test]
fn short_reads_are_reassembled_and_non_media_errors_never_become_zeros() -> io::Result<()> {
    let options = Options {
        salvage: true,
        ..Options::default()
    };
    let mut map = Vec::new();
    let mut bytes = [0; 12];
    let cancel = Cancel::default();
    let short = Reader(|offset: u64, dst: &mut [u8]| {
        dst[0] = offset as u8;
        Ok(1)
    });
    assert_eq!(
        read_block(&short, 2, &mut bytes, &mut map, &options, &cancel)?,
        0
    );
    assert_eq!(bytes, [2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13]);
    for kind in [
        ErrorKind::PermissionDenied,
        ErrorKind::InvalidInput,
        ErrorKind::Interrupted,
        ErrorKind::UnexpectedEof,
    ] {
        let reader = Reader(|_: u64, _: &mut [u8]| {
            if kind == ErrorKind::UnexpectedEof {
                Ok(0)
            } else {
                Err(kind.into())
            }
        });
        let result = read_block(&reader, 0, &mut bytes, &mut map, &options, &cancel);
        assert_eq!(result.unwrap_err().kind(), kind);
    }
    let abort = Reader(|_: u64, _: &mut [u8]| {
        cancel.cancel();
        Err(media_failure())
    });
    let result = read_block(&abort, 0, &mut bytes, &mut map, &options, &cancel);
    assert_eq!(result.unwrap_err().kind(), ErrorKind::Interrupted);
    assert!(map.is_empty());
    Ok(())
}

#[cfg(unix)]
#[test]
fn reject_destination_on_same_device_from_synthetic_metadata() -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().canonicalize()?;
    let file = dir.join("fixture");
    fs::write(&file, [0; 512])?;
    let mut simulated = Header::read(&File::open(file)?, 512)?;
    simulated.block_device = true;
    simulated.rdev = dir.metadata()?.dev();
    let out = dir.join("out");
    assert!(Output::open(&out, &simulated, false).is_err());
    assert!(!out.exists());
    Ok(())
}
