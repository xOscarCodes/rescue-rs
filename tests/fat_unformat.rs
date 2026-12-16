use rescue::{
    Cancel,
    fatvol::unformat::{self, Entry},
};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, io, path::Path, process::Command};

fn put16(b: &mut [u8], at: usize, n: usize) {
    b[at..at + 2].copy_from_slice(&(n as u16).to_le_bytes());
}
fn put32(b: &mut [u8], at: usize, n: usize) {
    b[at..at + 4].copy_from_slice(&(n as u32).to_le_bytes());
}
fn slot(d: &mut [u8], at: usize, name: &[u8; 11], attr: u8, cluster: usize, size: usize) {
    d[at..at + 32].fill(0);
    d[at..at + 11].copy_from_slice(name);
    d[at + 11] = attr;
    put16(d, at + 20, cluster >> 16);
    put16(d, at + 26, cluster);
    put32(d, at + 28, size);
}
fn dots(d: &mut [u8], at: usize, cluster: usize, parent: usize) {
    slot(d, at, b".          ", 16, cluster, 0);
    slot(d, at + 32, b"..         ", 16, parent, 0);
}
fn fixture(ss: usize) -> Vec<u8> {
    // Lost FAT and root. The data area begins at sector 8, with two
    // sectors per cluster. Directories 3 and 6 survive. File starts at 8.
    let mut d = vec![0; ss * 128];
    dots(&mut d, 10 * ss, 3, 0);
    dots(&mut d, 16 * ss, 6, 3);
    slot(&mut d, 10 * ss + 64, b"CHILD      ", 16, 6, 0);
    slot(&mut d, 16 * ss + 64, b"TEST    BIN", 32, 8, 2 * ss + 5);
    d[20 * ss..22 * ss + 5].fill(0x5a);
    d[22 * ss + 5..24 * ss].fill(0xaa);
    d
}
fn list(src: &Path, base: u64, len: u64, ss: u32) -> io::Result<Vec<Entry>> {
    let mut results = Vec::new();
    unformat::list(src, base, len, ss, &Cancel::default(), |e| results.push(e))?;
    Ok(results)
}

#[test]
fn lost_root_and_tables_nonzero_offset_no_slack_or_clobber() -> io::Result<()> {
    for ss in [512, 1024, 2048, 4096] {
        let dir = tempfile::tempdir()?;
        let src = dir.path().join("image");
        let dst = dir.path().join("data");
        let volume = fixture(ss);
        let mut disk = vec![0x33; 3 * ss];
        disk.extend_from_slice(&volume);
        disk.extend_from_slice(&[0x99; 77]);
        fs::write(&src, &disk)?;
        let base = 3 * ss as u64;
        let len = volume.len() as u64;
        let results = list(&src, base, len, ss as u32)?;
        assert_eq!(results.len(), 1);
        let e = &results[0];
        assert_eq!(e.path, "/inode_6/TEST.BIN");
        assert_eq!(e.id, base + (16 * ss + 64) as u64);
        assert_eq!(e.offset, base + (20 * ss) as u64);
        assert_eq!(e.size, (2 * ss + 5) as u64);
        assert_eq!(e.cluster_size, (2 * ss) as u64);
        assert!(e.estimated);
        let cancel = Cancel::default();
        let save = |id| unformat::recover(&src, base, len, ss as u32, id, &dst, &cancel);
        assert!(save(e.id + 32).is_err());
        assert!(!dst.exists());
        let digest = save(e.id)?;
        let expected = vec![0x5a; 2 * ss + 5];
        assert_eq!(digest, format!("{:x}", Sha256::digest(&expected)));
        assert_eq!(fs::read(&dst)?, expected);
        assert_eq!(save(e.id).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert!(unformat::recover(&src, base, len, ss as u32, e.id, &src, &cancel).is_err());
        assert!(fs::read(&src)? == disk);
        assert_eq!(fs::read_dir(dir.path())?.count(), 2);
    }
    Ok(())
}

#[test]
fn skips_reused_ambiguous_deleted_and_out_of_volume_runs() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("image");
    let mut d = fixture(512);
    let len = d.len() as u64;
    let child = 16 * 512;
    slot(&mut d, child + 96, b"ALIAS   BIN", 32, 9, 2);
    slot(&mut d, child + 128, b"DOTS    BIN", 32, 3, 5);
    slot(&mut d, child + 160, b"\xe5OST    BIN", 32, 11, 5);
    slot(&mut d, child + 192, b"OUTSIDE BIN", 32, 61, 1025);
    fs::write(&src, &d)?;
    assert!(list(&src, 0, len, 512)?.is_empty());
    // A quick format left fresh FAT12 tables. Any allocated or disputed
    // cluster in the old file's estimate excludes the whole file.
    let mut d = fixture(512);
    d[..11].copy_from_slice(b"\xeb\x3c\x90TESTFAT ");
    put16(&mut d, 11, 512);
    d[13] = 2;
    put16(&mut d, 14, 2);
    d[16] = 2;
    put16(&mut d, 17, 64);
    put16(&mut d, 19, 128);
    d[21] = 0xf8;
    put16(&mut d, 22, 1);
    d[510..512].copy_from_slice(&[0x55, 0xaa]);
    for at in [2 * 512, 3 * 512] {
        d[at..at + 3].copy_from_slice(&[0xf8, 0xff, 0xff]);
    }
    fs::write(&src, &d)?;
    let id = list(&src, 0, len, 512)?[0].id;
    for at in [2 * 512, 3 * 512] {
        put16(&mut d, at + 13, 0xfff0);
        fs::write(&src, &d)?;
        assert!(list(&src, 0, len, 512)?.is_empty());
        let dst = dir.path().join("refused");
        assert!(unformat::recover(&src, 0, len, 512, id, &dst, &Cancel::default()).is_err());
        assert!(!dst.exists());
    }
    Ok(())
}

#[test]
fn rejects_inconsistent_geometry_invalid_ranges_and_cancellation() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("image");
    let mut d = fixture(512);
    let len = d.len() as u64;
    fs::write(&src, &d)?;
    for (base, length, sector) in [
        (0, len, 0),
        (0, len, 256),
        (512, len, 512),
        (1, len - 1, 512),
        (u64::MAX - 511, len, 512),
    ] {
        assert!(list(&src, base, length, sector).is_err());
    }
    let cancel = Cancel::default();
    cancel.cancel();
    assert!(unformat::list(&src, 0, len, 512, &cancel, |_| panic!()).is_err());
    d[16 * 512 + 32] = 0;
    fs::write(&src, &d)?;
    assert!(list(&src, 0, len, 512).is_err());
    dots(&mut d, 16 * 512, 6, 3);
    dots(&mut d, 40 * 512, 3, 0);
    dots(&mut d, 43 * 512, 6, 3);
    fs::write(&src, &d)?;
    assert!(list(&src, 0, len, 512).is_err());
    let mut d = fixture(512);
    d[512..520].copy_from_slice(b"EFI PART");
    fs::write(&src, &d)?;
    assert!(list(&src, 0, len, 512).is_err());
    Ok(())
}

fn check(cmd: &mut Command) -> io::Result<()> {
    let output = cmd.output()?;
    assert!(output.status.success(), "{cmd:?} {output:?}");
    Ok(())
}
const VOLUMES: [(u8, u64); 3] = [(12, 1440 << 10), (16, 32 << 20), (32, 64 << 20)];

fn format_volume(src: &Path, bits: u8) -> io::Result<()> {
    check(
        Command::new("mkfs.fat")
            .args(["-F", &bits.to_string()])
            .arg(src),
    )
}

fn copy_into(src: &Path, data: &Path, name: &str) -> io::Result<()> {
    check(Command::new("mcopy").arg("-i").arg(src).arg(data).arg(name))
}

fn populate(src: &Path, bits: u8, len: u64, data: &Path) -> io::Result<Vec<u8>> {
    fs::File::create_new(src)?.set_len(len)?;
    format_volume(src, bits)?;
    check(
        Command::new("mmd")
            .arg("-i")
            .arg(src)
            .args(["::A", "::A/B"]),
    )?;
    let payload = (0..42000).map(|x| (x % 251) as u8).collect::<Vec<_>>();
    fs::write(data, &payload)?;
    copy_into(src, data, "::A/B/Family history.bin")?;
    Ok(payload)
}

#[test]
#[ignore = "requires mkfs.fat, mmd and mcopy"]
fn native_quick_format() -> io::Result<()> {
    for (bits, len) in VOLUMES {
        let dir = tempfile::tempdir()?;
        let src = dir.path().join("image");
        let data = dir.path().join("before");
        let dst = dir.path().join("after");
        let payload = populate(&src, bits, len, &data)?;
        assert!(list(&src, 0, len, 512).is_err());
        format_volume(&src, bits)?;
        let entries = list(&src, 0, len, 512)?;
        assert_eq!(entries.len(), 1);
        let e = &entries[0];
        assert!(e.path.ends_with("/Family history.bin"));
        assert!(e.estimated);
        eprintln!("FAT{bits} {e:?}");
        unformat::recover(&src, 0, len, 512, e.id, &dst, &Cancel::default())?;
        assert_eq!(fs::read(&dst)?, payload);
        copy_into(&src, &data, "::NEW.BIN")?;
        assert!(list(&src, 0, len, 512).is_err());
    }
    Ok(())
}

fn compare_photorec(
    src: &Path,
    scope: &str,
    expected: &BTreeMap<String, Vec<u8>>,
    cluster_size: u64,
) -> io::Result<()> {
    let exe = Path::new(&std::env::var_os("REFERENCE_BIN").expect("set REFERENCE_BIN"))
        .join("photorec")
        .canonicalize()?;
    // PhotoRec appends to its log. Isolate each run, including HOME and session files.
    let run = tempfile::tempdir()?;
    // Keep the subsequent carving pass deterministic. The unformat pass
    // independently infers its cluster size from the surviving directories.
    let script = format!(
        "partition_none,blocksize,512,fileopt,everything,disable,bmp,enable,{scope},search,status=unformat"
    );
    check(
        Command::new(exe)
            .current_dir(run.path())
            .env("HOME", run.path())
            .args(["/log", "/d", "recovered", "/cmd"])
            .arg(src.canonicalize()?)
            .arg(script),
    )?;
    let log = fs::read_to_string(run.path().join("photorec.log"))?;
    assert!(
        log.contains("Pass 0 (blocksize=512) STATUS_UNFORMAT"),
        "{log}"
    );
    assert!(log.contains("PhotoRec exited normally."), "{log}");
    if expected.is_empty() {
        assert!(log.contains("Can't find FAT cluster size"), "{log}");
    } else {
        let selected = format!("Selected: sectors_per_cluster={},", cluster_size / 512);
        assert!(log.contains(&selected), "{log}");
    }
    // Compare actual files, not the total logged after the later carving passes.
    let mut paths = Vec::new();
    let out = run.path().join("recovered.1");
    assert!(!run.path().join("recovered.2").exists(), "{log}");
    for dir in fs::read_dir(&out)? {
        let dir = dir?;
        if dir.file_name() == "report.xml" {
            continue;
        }
        assert!(
            dir.file_type()?.is_dir(),
            "unexpected carving output {dir:?}"
        );
        for file in fs::read_dir(dir.path())? {
            let file = file?;
            let path = format!(
                "/{}/{}",
                dir.file_name().to_string_lossy(),
                file.file_name().to_string_lossy()
            );
            assert!(
                log.contains(&format!("fat_copy_file recovered.1{path}")),
                "{log}"
            );
            let bytes = fs::read(file.path())?;
            assert!(
                expected.get(&path) == Some(&bytes),
                "{scope} unexpected {path} ({} bytes)\n{log}",
                bytes.len()
            );
            paths.push(path);
        }
    }
    paths.sort();
    assert!(
        paths.iter().eq(expected.keys()),
        "{scope} {paths:?} vs {:?}\n{log}",
        expected.keys()
    );
    Ok(())
}

#[test]
#[ignore = "requires mkfs.fat, mmd, mcopy and a pinned noninteractive PhotoRec in REFERENCE_BIN"]
fn pinned_photorec_unformat() -> io::Result<()> {
    for (bits, len) in VOLUMES {
        let dir = tempfile::tempdir()?;
        let src = dir.path().join("volume.img");
        let data = dir.path().join("before");
        let payload = populate(&src, bits, len, &data)?;
        let short = b"abcde\n".to_vec();
        fs::write(&data, &short)?;
        copy_into(&src, &data, "::A/SHORT.TXT")?;

        // The FAT32 root takes cluster 2. On FAT12 and FAT16 it is outside the heap.
        let parent = if bits == 32 { 3 } else { 2 };
        let expected = BTreeMap::from([
            (format!("/inode_{parent}/SHORT.TXT"), short),
            (format!("/inode_{}/Family history.bin", parent + 1), payload),
        ]);
        let mut boot = [0; 512];
        io::Read::read_exact(&mut fs::File::open(&src)?, &mut boot)?;
        let cluster_size = u64::from(boot[13]) * 512;
        // Whole-space PhotoRec also copies allocated files. Rust requires free space.
        let err = list(&src, 0, len, 512).unwrap_err();
        assert!(
            err.to_string()
                .contains("need two surviving FAT directories"),
            "{err}"
        );
        compare_photorec(&src, "freespace", &BTreeMap::new(), cluster_size)?;
        compare_photorec(&src, "wholespace", &expected, cluster_size)?;
        eprintln!("FAT{bits} intact: Rust refused, PhotoRec freespace 0, wholespace 2");

        format_volume(&src, bits)?;
        let mut recovered = BTreeMap::new();
        for e in list(&src, 0, len, 512)? {
            assert!(e.estimated);
            assert_eq!(e.cluster_size, cluster_size);
            let dst = dir.path().join(e.id.to_string());
            let digest = unformat::recover(&src, 0, len, 512, e.id, &dst, &Cancel::default())?;
            let bytes = fs::read(dst)?;
            assert_eq!(e.size, bytes.len() as u64);
            assert_eq!(digest, format!("{:x}", Sha256::digest(&bytes)));
            assert!(
                expected.get(&e.path) == Some(&bytes),
                "FAT{bits} unexpected {e:?}"
            );
            assert!(recovered.insert(e.path, bytes).is_none());
        }
        assert!(
            recovered.keys().eq(expected.keys()),
            "FAT{bits} {:?}",
            recovered.keys()
        );
        for scope in ["freespace", "wholespace"] {
            compare_photorec(&src, scope, &recovered, cluster_size)?;
        }
        for (name, bytes) in recovered {
            eprintln!(
                "FAT{bits} quick format: Rust and both PhotoRec scopes {name} {} bytes, cluster {cluster_size}",
                bytes.len()
            );
        }
    }
    Ok(())
}
