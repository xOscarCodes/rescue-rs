//! Test image bytes and partition interpretation only. No bootstrap is run.
use rescue::{
    Cancel,
    disk::{clear_mbr, inspect, restore_mbr_code},
};
use sha2::{Digest, Sha256};
use std::{fs, io, process::Command};

fn entry(b: &mut [u8], at: usize, ty: u8, lba: u32, sectors: u32) {
    b[at + 4] = ty;
    b[at + 8..at + 12].copy_from_slice(&lba.to_le_bytes());
    b[at + 12..at + 16].copy_from_slice(&sectors.to_le_bytes());
}

fn image(ss: usize) -> Vec<u8> {
    let mut bytes = vec![0; ss * 128];
    bytes[..440].fill(0x9a);
    bytes[440..446].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
    bytes[446] = 128;
    entry(&mut bytes, 446, 0x83, 8, 32);
    entry(&mut bytes, 462, 0x0f, 48, 80);
    bytes[510..512].copy_from_slice(&[0x55, 0xaa]);
    bytes[512..ss].fill(0xc3);
    let ebr = &mut bytes[48 * ss..49 * ss];
    ebr[..446].fill(0x4d);
    entry(ebr, 446, 7, 1, 48);
    ebr[510..512].copy_from_slice(&[0x55, 0xaa]);
    bytes[8 * ss..40 * ss].fill(0x33);
    bytes[49 * ss..97 * ss].fill(0x77);
    bytes
}

#[test]
fn exact_replacement_ranges_and_partition_roundtrip() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let cancel = Cancel::default();
    for sector in [512u32, 1024, 2048, 4096] {
        let source = tmp.path().join(format!("{sector}.img"));
        let clear = source.with_extension("clear");
        let bootstrap = source.with_extension("code");
        let original = image(sector as usize);
        fs::write(&source, &original)?;
        let before = inspect(&source, sector, false, &cancel)?;
        assert_eq!(before.partitions.len(), 2);
        assert_eq!(before.partitions[1].source, "EBR");

        clear_mbr(&source, &clear, sector, &cancel)?;
        let changed = fs::read(&clear)?;
        assert_eq!(changed[..446], original[..446]);
        assert_eq!(changed[446..510], [0; 64]);
        assert!(changed[510..] == original[510..]);
        let empty = inspect(&clear, sector, false, &cancel)?;
        assert!(empty.partitions.is_empty() && empty.warnings.is_empty());
        assert_eq!(empty.scheme, "unknown");

        restore_mbr_code(&source, &bootstrap, sector, &cancel)?;
        let restored = fs::read(&bootstrap)?;
        assert_eq!(
            format!("{:x}", Sha256::digest(&restored[..440])),
            "a258bfc518f4ca8a76914a1194d45d8ec22a98baf22cd903281705e97bdb964c"
        );
        assert!(restored[440..] == original[440..]);
        let after = inspect(&bootstrap, sector, false, &cancel)?;
        assert_eq!(before.partitions, after.partitions);
        assert!(after.warnings.is_empty());
        let no_op = source.with_extension("again");
        assert!(restore_mbr_code(&bootstrap, &no_op, sector, &cancel).is_err());
        assert!(!no_op.exists());
        clear_mbr(&bootstrap, &no_op, sector, &cancel)?;
        let cleared_code = fs::read(&no_op)?;
        assert_eq!(cleared_code[..446], restored[..446]);
        assert_eq!(cleared_code[446..510], [0; 64]);
        assert!(cleared_code[510..] == restored[510..]);
        assert!(fs::read(&source)? == original);
    }
    Ok(())
}

#[test]
fn refuses_protective_hybrid_corrupt_or_ambiguous_sector_zero() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let source = tmp.path().join("disk");
    let dst = tmp.path().join("copy");
    let cancel = Cancel::default();
    let refuse = |bytes: &[u8], sector: u32| -> io::Result<()> {
        fs::write(&source, bytes)?;
        for op in [clear_mbr, restore_mbr_code] {
            assert!(op(&source, &dst, sector, &cancel).is_err());
            assert!(!dst.exists());
            assert!(fs::read(&source)? == bytes);
        }
        Ok(())
    };
    for sector in [512u32, 4096] {
        let ss = sector as usize;
        let original = image(ss);
        for pos in [ss, 127 * ss, 512, original.len() - 512] {
            let mut altered = original.clone();
            altered[pos..pos + 8].copy_from_slice(b"EFI PART");
            refuse(&altered, sector)?;
        }
        for (offset, value) in [
            (450, 0xee),
            (466, 0xee),
            (510, 0),
            (446, 2),
            (462, 128),
            (458, 0),
            (454, 64),
            (48 * ss + 510, 0),
            (48 * ss + 450, 0xee),
            (478, 1),
        ] {
            let mut altered = original.clone();
            altered[offset] = value;
            refuse(&altered, sector)?;
        }
        let mut whole_volume = original.clone();
        whole_volume[3..11].copy_from_slice(b"NTFS    ");
        whole_volume[11..13].copy_from_slice(&(sector as u16).to_le_bytes());
        whole_volume[13] = 1;
        whole_volume[40..48].copy_from_slice(&127u64.to_le_bytes());
        whole_volume[48..56].copy_from_slice(&4u64.to_le_bytes());
        refuse(&whole_volume, sector)?;
        let mut empty = original.clone();
        empty[446..510].fill(0);
        refuse(&empty, sector)?;
        refuse(&original[..ss], sector)?;
        refuse(&original[1..], sector)?;
        refuse(&original, 0)?;
    }
    Ok(())
}

#[test]
fn refuses_in_place_collisions_and_cancellation() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let source = tmp.path().join("disk");
    let dst = tmp.path().join("copy");
    let original = image(512);
    fs::write(&source, &original)?;
    fs::write(&dst, b"keep")?;
    for op in [clear_mbr, restore_mbr_code] {
        let cancel = Cancel::default();
        assert!(op(&source, &source, 512, &cancel).is_err());
        assert_eq!(
            op(&source, &dst, 512, &cancel).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        cancel.cancel();
        assert!(op(&source, &tmp.path().join("aborted"), 512, &cancel).is_err());
        assert_eq!(fs::read_dir(tmp.path())?.count(), 2);
        assert!(fs::read(&source)? == original);
        assert_eq!(fs::read(&dst)?, b"keep");
    }
    Ok(())
}

#[test]
#[ignore = "requires sfdisk on PATH"]
fn native_sfdisk_confirms_entries_and_disk_identifier() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("input.img");
    let restored = tmp.path().join("restored.img");
    let cleared = tmp.path().join("cleared.img");
    fs::write(&src, image(512))?;
    let cancel = Cancel::default();
    restore_mbr_code(&src, &restored, 512, &cancel)?;
    clear_mbr(&src, &cleared, 512, &cancel)?;
    for (path, count) in [(&src, 3), (&restored, 3), (&cleared, 0)] {
        let output = Command::new("sfdisk").arg("--json").arg(path).output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let json: serde_json::Value = serde_json::from_slice(&output.stdout)?;
        let table = &json["partitiontable"];
        assert_eq!(table["id"], "0x04030201");
        assert_eq!(table["partitions"].as_array().map_or(0, Vec::len), count);
        if count != 0 {
            assert_eq!(table["partitions"][0]["bootable"], true);
            assert_eq!(table["partitions"][2]["start"], 49);
        }
    }
    Ok(())
}
