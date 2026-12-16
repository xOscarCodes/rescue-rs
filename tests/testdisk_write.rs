//! All writes, including those by native TestDisk, use generated files in
//! private temporary directories. Never execute any recovered bootstrap.
use rescue::{
    Cancel, disk,
    testdisk_cmd::{Report, TableChange, TableReport, parse},
};
use sha2::{Digest, Sha256};
use std::{fs, io, path::Path, process::Command};

#[path = "common/boot.rs"]
mod boot;
#[path = "common/ext_cmd.rs"]
mod ext;
#[path = "common/ntfs.rs"]
mod ntfs;

use boot::{SS, exfat, fat32, put16, put32};

const DELETE: &str = "partition_i386,delete";
const CODE: &str = "partition_i386,mbr_code";
const MBR: &str = "partition_i386,analyse,search,write";
const GPT: &str = "partition_gpt,analyse,search,noconfirm,write";
const START: usize = 64;

fn embed(ss: usize, volume: &[u8]) -> Vec<u8> {
    let mut d = vec![0; START * ss];
    d[440..446].copy_from_slice(b"diskID");
    d[510..512].copy_from_slice(&[0x55, 0xaa]);
    d.extend_from_slice(volume);
    d.resize(d.len() + START * ss, 0);
    d
}

fn master(ss: usize) -> Vec<u8> {
    let mut d = embed(ss, &fat32(ss, 6));
    d[..440].fill(0x6e);
    d[462] = 0x80;
    d[466] = 0x0c;
    put32(&mut d, 470, START);
    put32(&mut d, 474, boot::BLOCKS);
    d[512..ss].fill(0x91);
    d
}

fn fixed_root(bits: u8) -> Vec<u8> {
    let (total, sectors) = if bits == 12 { (128, 1) } else { (8192, 32) };
    let mut v = vec![0; total * SS];
    v[..11].copy_from_slice(b"\xeb\x3c\x90MSDOS5.0");
    put16(&mut v, 11, SS);
    v[13] = 1;
    v[14] = 1;
    v[16] = 2;
    put16(&mut v, 17, 16);
    put16(&mut v, 19, total);
    v[21] = 0xf8;
    put16(&mut v, 22, sectors);
    put16(&mut v, 510, 0xaa55);
    for i in [1, 1 + sectors] {
        let start = i * SS;
        v[start] = 0xf8;
        v[start + 1..start + if bits == 12 { 3 } else { 4 }].fill(0xff);
    }
    v
}

fn save(script: &str, src: &Path, dst: &Path, bytes: u64) -> io::Result<TableReport> {
    let plan = parse(script)?;
    assert!(plan.needs_output());
    let r = plan.execute(src, Some(dst), 1, bytes, &Cancel::default(), |_| Ok(()))?;
    let Report::Table(report) = r else {
        panic!("{r:?}")
    };
    assert_eq!(report.bytes, bytes);
    Ok(report)
}

fn copy(script: &str, data: &[u8]) -> io::Result<(TableReport, Vec<u8>)> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("input.img");
    let dst = dir.path().join("output.img");
    fs::write(&src, data)?;
    let report = save(script, &src, &dst, data.len() as u64)?;
    assert!(fs::read(&src)? == data);
    let out = fs::read(&dst)?;
    assert_eq!(out.len(), data.len());
    assert!(out != data);
    Ok((report, out))
}

fn refuse(script: &str, data: &[u8]) -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("input.img");
    let dst = dir.path().join("output.img");
    fs::write(&src, data)?;
    assert!(save(script, &src, &dst, u64::MAX).is_err(), "{script}");
    assert!(fs::read(src)? == data);
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
fn legacy_changes_are_confined_to_the_exact_ranges() -> io::Result<()> {
    for ss in [512, 4096] {
        let cmd = |action| format!("partition_i386,geometry,N,{ss},{action}");
        let data = master(ss);
        let (report, cleared) = copy(&cmd("delete"), &data)?;
        assert_eq!(report.change, TableChange::Delete);
        assert_eq!(report.partitions, 0);
        let mut expected = data.clone();
        expected[446..510].fill(0);
        assert!(cleared == expected);
        let (report, code) = copy(&cmd("mbr_code"), &data)?;
        assert_eq!(report.change, TableChange::MbrCode);
        assert_eq!(report.partitions, 1);
        assert!(code[440..] == data[440..]);
        assert_eq!(
            format!("{:x}", Sha256::digest(&code[..440])),
            "a258bfc518f4ca8a76914a1194d45d8ec22a98baf22cd903281705e97bdb964c"
        );
        refuse(&cmd("mbr_code"), &code)?;
        refuse(&cmd("delete"), &cleared)?;
    }
    for at in [466, 510, 462, 478] {
        let mut data = master(SS);
        data[at] = 0xee;
        for script in [DELETE, CODE] {
            refuse(script, &data)?;
        }
    }
    Ok(())
}

#[test]
fn require_a_fresh_file_full_quota_and_valid_geometry() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("input.img");
    let dst = temp.path().join("existing");
    let new = temp.path().join("new");
    fs::write(&dst, b"keep")?;
    for script in [DELETE, CODE, MBR, GPT] {
        let data = if script.ends_with("write") {
            embed(SS, &fixed_root(12))
        } else {
            master(SS)
        };
        fs::write(&src, &data)?;
        let len = data.len() as u64;
        let cancel = Cancel::default();
        let mut plan = parse(script)?;
        let run = |path, files, limit| plan.execute(&src, path, files, limit, &cancel, |_| Ok(()));
        assert!(run(None, 1, len).is_err());
        assert!(run(Some(&src), 1, len).is_err());
        assert_eq!(
            run(Some(&dst), 1, len).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(run(Some(&new), 0, len).is_err());
        assert!(run(Some(&new), 1, len - 1).is_err());
        cancel.cancel();
        assert!(run(Some(&new), 1, len).is_err());
        plan.partition = Some(1);
        assert!(
            plan.execute(&src, Some(&new), 1, len, &Cancel::default(), |_| Ok(()))
                .is_err()
        );
        assert_eq!(fs::read(&dst)?, b"keep");
        assert!(fs::read(&src)? == data);
        assert_eq!(fs::read_dir(temp.path())?.count(), 2);
        refuse(&script.replacen(',', ",geometry,C,99,", 1), &data)?;
        refuse(script, &data[..data.len() - 1])?;
    }
    Ok(())
}

#[test]
fn recover_all_verified_primaries_and_preserve_payloads() -> io::Result<()> {
    for ss in [512, 4096] {
        let a = fat32(ss, 6);
        let b = exfat(ss);
        let data = embed(ss, &[a.clone(), b.clone()].concat());
        for (scheme, script) in [("MBR", MBR), ("GPT", GPT)] {
            let script = script.replacen(',', &format!(",geometry,N,{ss},"), 1);
            let (report, out) = copy(&script, &data)?;
            assert_eq!(report.change, TableChange::Write);
            assert_eq!(report.partitions, 2);
            assert_eq!(report.scheme, scheme);
            assert_eq!(out[..446], data[..446]);
            let at = ss * START;
            assert!(out[at..at + a.len() + b.len()] == data[at..at + a.len() + b.len()]);
            if scheme == "MBR" {
                assert!(out[512..] == data[512..]);
                assert_eq!((out[446], out[462]), (0x80, 0));
            }
            let file = tempfile::NamedTempFile::new()?;
            fs::write(file.path(), &out)?;
            let l = disk::inspect(file.path(), ss as u32, false, &Cancel::default())?;
            assert_eq!(l.scheme, scheme);
            assert!(l.warnings.is_empty());
            assert_eq!(l.partitions.len(), 2);
            for (p, name, offset) in [
                (&l.partitions[0], "FAT32", at),
                (&l.partitions[1], "exFAT", at + a.len()),
            ] {
                assert_eq!(p.offset, offset as u64);
                assert_eq!(p.size, a.len() as u64);
                assert_eq!(p.filesystem.as_deref(), Some(name));
            }
            refuse(&script, &out)?;
        }
    }
    Ok(())
}

#[test]
fn check_fixed_root_fat_ntfs_and_ext_geometry() -> io::Result<()> {
    for (bits, kind) in [(12, 1), (16, 0x0e)] {
        let mut data = embed(SS, &fixed_root(bits));
        assert_eq!(copy(MBR, &data)?.1[450], kind);
        data[(START + 1) * SS] = 0; // primary allocation table disagrees
        refuse(MBR, &data)?;
    }
    let mut nt = ntfs::fixture(SS);
    let vol = &mut nt[ntfs::BASE..ntfs::BASE + (ntfs::CLUSTERS + 1) * SS];
    for pos in [0, ntfs::CLUSTERS * SS] {
        put32(vol, pos + 28, START);
    }
    assert_eq!(copy(MBR, &embed(SS, vol))?.1[450], 7);
    vol[ntfs::CLUSTERS * SS + 72] ^= 1;
    refuse(MBR, &embed(SS, vol))?;
    let mut ext = ext::volume();
    assert_eq!(copy(MBR, &embed(SS, &ext))?.1[450], 0x83);
    let mut conflict = vec![0; ext.len()];
    conflict[..boot::BLOCKS * SS].copy_from_slice(&fat32(SS, 6));
    conflict[1024..2048].copy_from_slice(&ext[1024..2048]);
    conflict[8 * SS..9 * SS].copy_from_slice(&ext[1024..1536]);
    refuse(MBR, &embed(SS, &conflict))?;
    put32(&mut ext, 1024 + 40, 0);
    refuse(MBR, &embed(SS, &ext))?;
    Ok(())
}

#[test]
fn no_partial_selection_backup_only_or_overwrite_of_other_metadata() -> io::Result<()> {
    let data = embed(SS, &fat32(SS, 6));
    for script in [MBR, GPT] {
        refuse(script, &vec![0; SS * 128])?;
        refuse(script, &master(SS))?;
        refuse(script, &fat32(SS, 6))?;
        let mut damaged = data.clone();
        damaged[START * SS..(START + 1) * SS].fill(0);
        refuse(script, &damaged)?;
        let mut nested = data.clone();
        nested[(START + 64) * SS..].copy_from_slice(&fixed_root(12));
        refuse(script, &nested)?;
        let mut ambiguous = data.clone();
        ambiguous[(START + 6) * SS + 67] ^= 1;
        refuse(script, &ambiguous)?;
        let mut stale = data.clone();
        stale[446] = 1;
        refuse(script, &stale)?;
        let mut damaged = data.clone();
        damaged[SS..SS + 8].copy_from_slice(b"EFI PART");
        refuse(script, &damaged)?;
    }
    let mut reserved = data.clone();
    reserved[SS * 3] = 1;
    refuse(GPT, &reserved)?;
    let mut reserved = data.clone();
    reserved[data.len() - SS * 3] = 1;
    refuse(GPT, &reserved)?;
    let five = embed(SS, &fixed_root(12).repeat(5));
    refuse(MBR, &five)?;
    // A valid first candidate does not authorize omitting another volume
    // with a bad FAT mirror.
    let mut two = embed(SS, &fixed_root(12).repeat(2));
    two[(START + boot::BLOCKS + 1) * SS] = 0;
    refuse(MBR, &two)?;
    refuse(GPT, &two)?;
    Ok(())
}

#[test]
fn restore_one_lost_gpt_without_changing_identifiers() -> io::Result<()> {
    let (_, valid) = copy(GPT, &embed(SS, &fixed_root(12)))?;
    let last = valid.len() - SS;
    for pos in [SS, last] {
        let mut damaged = valid.clone();
        damaged[pos..pos + SS].fill(0);
        let (_, fixed) = copy("partition_gpt,analyze,search,write", &damaged)?;
        assert!(fixed == valid);
        refuse(MBR, &damaged)?;
        let mut extra = damaged.clone();
        let start = (START + 1) * SS;
        extra[start..start + boot::BLOCKS * SS].copy_from_slice(&fixed_root(12));
        refuse(GPT, &extra)?;
        let mut conflict = damaged.clone();
        conflict[4096..4104].copy_from_slice(b"EFI PART");
        refuse(GPT, &conflict)?;
        damaged[466] = 0x07;
        refuse(GPT, &damaged)?;
    }
    let mut divergent = valid.clone();
    divergent[last + 56] ^= 1;
    put32(&mut divergent, last + 16, 0);
    let crc = crc32fast::hash(&divergent[last..last + 92]);
    put32(&mut divergent, last + 16, crc as usize);
    refuse(GPT, &divergent)?;
    Ok(())
}

#[cfg(feature = "cli")]
#[test]
fn aliases_require_an_explicit_output_and_report_the_change() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("input.img");
    for (script, action) in [(DELETE, "delete"), (CODE, "mbr_code"), (MBR, "write")] {
        let data = if script == MBR {
            embed(SS, &fixed_root(12))
        } else {
            master(SS)
        };
        fs::write(&src, &data)?;
        let dst = dir.path().join(action);
        let run = |destination: Option<&Path>| {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_rescue"));
            cmd.arg("--json");
            if let Some(path) = destination {
                cmd.arg("/d").arg(path);
            }
            cmd.arg("/cmd").arg(&src).arg(script).output()
        };
        assert!(!run(None)?.status.success());
        assert!(!dst.exists());
        let out = run(Some(&dst))?;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let summary: serde_json::Value = serde_json::from_slice(&out.stdout)?;
        assert_eq!(summary["event"], "summary");
        assert_eq!(summary["data"]["change"], action);
        assert_eq!(summary["data"]["bytes"], data.len());
        assert!(fs::read(&dst)? == copy(script, &data)?.1);
        assert!(fs::read(&src)? == data);
    }
    Ok(())
}

// Restrict C to an expendable, generated copy and disable disk enumeration.
// The noninteractive build handles delete and mbr_code without prompts.
// For table writes tpartwr.c consumes noconfirm before the write command.
fn native(script: &str, data: &[u8]) -> io::Result<Vec<u8>> {
    let tmp = tempfile::tempdir()?;
    let image = tmp.path().join("reference.img");
    fs::write(&image, data)?;
    let bin = std::env::var_os("REFERENCE_BIN").expect("set REFERENCE_BIN");
    let result = Command::new(Path::new(&bin).join("testdisk"))
        .current_dir(tmp.path())
        .args(["/safe", "/log", "/cmd"])
        .arg(&image)
        .arg(script)
        .output()?;
    let log = fs::read_to_string(tmp.path().join("testdisk.log"))?;
    assert!(
        result.status.success()
            && log.contains("TestDisk exited normally")
            && !log.contains("Syntax error")
            && (!script.ends_with("write") || log.contains("write!")),
        "{script}\n{log}"
    );
    let changed = fs::read(image)?;
    assert!(changed != data, "{script}\n{log}");
    Ok(changed)
}

#[test]
#[ignore = "requires pinned noninteractive TestDisk in REFERENCE_BIN"]
fn native_delete_and_mbr_code_are_byte_identical() -> io::Result<()> {
    let data = master(SS);
    for script in [DELETE, CODE] {
        let expected = native(script, &data)?;
        let (_, observed) = copy(script, &data)?;
        assert!(observed == expected, "{script}");
    }
    Ok(())
}

#[test]
#[ignore = "requires pinned noninteractive TestDisk in REFERENCE_BIN and mkfs.fat"]
fn native_write_matches_mbr_bytes_and_gpt_volume_extents() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let volume = tmp.path().join("fat.img");
    fs::File::create(&volume)?.set_len(8 << 20)?;
    let status = Command::new("mkfs.fat")
        .args(["-F", "12", "-h", "2048"])
        .arg(&volume)
        .output()?;
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let mut data = vec![0; 12 << 20];
    data[440..446].copy_from_slice(b"diskID");
    data[510..512].copy_from_slice(&[0x55, 0xaa]);
    data[1 << 20..9 << 20].copy_from_slice(&fs::read(volume)?);
    let mbr = "partition_i386,analyse,search,noconfirm,write";
    let expected = native(mbr, &data)?;
    assert!(copy(mbr, &data)?.1 == expected);

    // GPT GUID generation, names and legacy CHS for the protective row
    // differ. Both copies must validate and lead to identical FAT bytes.
    let inspect = |image: &[u8]| -> io::Result<_> {
        let path = tmp.path().join("check.img");
        fs::write(&path, image)?;
        let mut l = disk::inspect(&path, SS as u32, false, &Cancel::default())?;
        assert_eq!(l.scheme, "GPT");
        assert!(l.warnings.is_empty(), "{l:?}");
        assert_eq!(l.partitions.len(), 1);
        let p = l.partitions.pop().unwrap();
        assert_eq!(p.filesystem.as_deref(), Some("FAT12"));
        assert_eq!((p.offset, p.size), (1 << 20, 8 << 20));
        assert!(image[1 << 20..9 << 20] == data[1 << 20..9 << 20]);
        Ok((p.order, p.kind, p.offset, p.size))
    };
    assert_eq!(
        inspect(&native(GPT, &data)?)?,
        inspect(&copy(GPT, &data)?.1)?
    );
    Ok(())
}
