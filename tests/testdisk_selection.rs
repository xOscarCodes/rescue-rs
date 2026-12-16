//! One temporary Advanced selection on disposable, ordinary files.
use rescue::{
    Cancel,
    disk::{Layout, layout_from_file},
    testdisk_cmd::{Event, Operation, Report, Selection, parse},
};
use std::{fs, io, path::Path, process::Command};

#[allow(dead_code)]
#[path = "common/boot.rs"]
mod boot;

const SS: usize = 512;
const MAC: &str = "partition_mac,advanced,addpart,s,64,S,127,T,83";
const XBOX: &str = "partition_xbox,advanced,addpart,s,64,S,127,T,01";
const GPT: &str = "partition_gpt,advanced,addpart,s,64,S,127,T,08";
const DOS: &str = "partition_i386,geometry,H,4,S,8,advanced,addpart,c,2,h,0,s,1,C,3,H,3,S,8,T,83";
const SUN: &str = "partition_sun,geometry,H,4,S,8,advanced,addpart,c,2,C,3,T,83";

fn disk(ss: usize) -> Vec<u8> {
    let mut raw = vec![0; 256 * ss];
    for (i, sector) in raw.chunks_exact_mut(ss).enumerate().skip(1) {
        sector.fill(i as u8);
    }
    raw
}

fn mbr(bytes: &mut [u8], kind: u8, first: usize, count: usize) {
    // Slot 1 deliberately empty.
    bytes[466] = kind;
    boot::put32(bytes, 470, first);
    boot::put32(bytes, 474, count);
    bytes[510..512].copy_from_slice(b"\x55\xaa");
}

fn preview(src: &Path, script: &str) -> io::Result<Layout> {
    let command = parse(script)?;
    assert_eq!(command.operation, Operation::Preview);
    assert!(!command.needs_output());
    let Report::Layout {
        layout,
        backup_sha256: None,
    } = command.execute(src, None, 0, 0, &Cancel::default(), |_| panic!())?
    else {
        panic!("missing layout preview")
    };
    Ok(layout)
}

fn copy(src: &Path, script: &str, dst: &Path) -> io::Result<Vec<u8>> {
    let result =
        parse(script)?.execute(src, Some(dst), 1, u64::MAX, &Cancel::default(), |_| Ok(()))?;
    let Report::Imaged(result) = result else {
        panic!()
    };
    let bytes = fs::read(dst)?;
    assert_eq!(result.bytes, bytes.len() as u64);
    Ok(bytes)
}

#[test]
fn accepts_only_explicit_complete_selections() {
    for script in [
        "advanced,addpart,s,64,S,127,T,01",
        "partition_none,advanced,addpart,s,64,S,127,T,01",
        "partition_humax,advanced,addpart,c,1,C,2,T,83",
        "partition_sun,advanced,addpart,c,1,C,2,T,83",
        "partition_mac,advanced,addpart,s,64,S,127",
        "partition_mac,advanced,addpart,s,7,S,127,T,01",
        "partition_mac,advanced,addpart,s,64,S,127,T,01,1,copy",
        "partition_mac,advanced,addpart,s,64,S,127,T,01,255,type,83,copy",
        "partition_xbox,advanced,addpart,s,3,S,127,T,01",
        "partition_xbox,advanced,addpart,s,64,S,63,T,01",
        "partition_gpt,advanced,addpart,s,64,s,64,T,01",
        "partition_gpt,advanced,addpart,s,64,S,127,T,83",
        "partition_gpt,advanced,addpart,s,64,S,127,T,0x",
        "partition_gpt,advanced,addpart,s,64,S,127,T,01,write",
        "partition_gpt,advanced,addpart,s,64,S,127,T,01,boot,backupfat",
        "partition_gpt,advanced,addpart,s,+1,S,127,T,01",
        "partition_gpt,advanced,addpart,s,1,S,18446744073709551615,T,01",
        "partition_gpt,advanced,addpart,s,1,S,18446744073709551616,T,01",
        "partition_i386,advanced,addpart,c,0,h,1,s,0,C,2,H,1,S,1,T,83",
        "partition_i386,advanced,addpart,c,0,h,1,s,1,C,2,H,255,S,1,T,83",
        "partition_i386,advanced,addpart,c,0,h,1,s,1,C,2,H,1,S,64,T,83",
        "partition_i386,advanced,addpart,c,0,h,1,s,1,C,18446744073709551615,H,1,S,1,T,83",
        "advanced,2,type,83",
        "partition_i386,advanced,type,83",
        "partition_humax,advanced,1,type,83",
        "partition_i386,advanced,2,type,0",
        "partition_i386,advanced,2,type,05",
        "partition_i386,advanced,2,type,0F",
        "partition_i386,advanced,2,type,85",
        "partition_i386,advanced,2,type,ee",
        "partition_i386,advanced,2,type,100",
        "partition_i386,advanced,2,type,0X8X",
        "partition_i386,advanced,2,type,+1",
        "partition_i386,advanced,2,type,01,boot,rebuildbs,write",
        "partition_gpt,advanced,2,type,38",
        "partition_gpt,advanced,2,type,22,boot,backupntfs",
        "partition_none,advanced,255,type,22,type,0c",
    ] {
        assert!(parse(script).is_err(), "{script}");
    }
    assert_eq!(
        parse("partition_mac,advanced,addpart,T,0XAF,S,127,s,64,255,copy")
            .unwrap()
            .selection,
        Some(Selection::Add {
            first: 64,
            last: 127,
            code: 0xaf
        })
    );
}

#[test]
fn inclusive_normalized_coordinates_and_bounded_copy() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("disk");
    for ss in [512, 4096] {
        let data = disk(ss);
        fs::write(&src, &data)?;
        for (i, script) in [MAC, XBOX, GPT, DOS, SUN].iter().enumerate() {
            let script = if script.contains("geometry") {
                script.replace("geometry", &format!("geometry,N,{ss}"))
            } else {
                script.replace("advanced", &format!("geometry,N,{ss},advanced"))
            };
            let layout = preview(&src, &script)?;
            let [row] = &layout.partitions[..] else {
                panic!()
            };
            assert_eq!(row.order, Some(255));
            assert_eq!((row.offset, row.size), (64 * ss as u64, 64 * ss as u64));
            assert_eq!(row.source.contains("Rust extension"), i >= 2);
            if let Some(geometry) = layout.geometry {
                assert_eq!(geometry.ranges.len(), 1);
                assert_eq!(geometry.ranges[0].end_lba, 127);
            }
            let dst = temp.path().join(format!("part-{ss}-{i}"));
            let bytes = copy(&src, &format!("{script},255,copy"), &dst)?;
            assert_eq!(bytes, &data[64 * ss..128 * ss]);
            assert_eq!(fs::read(&src)?, data);
        }
    }
    let script = "partition_mac,advanced,addpart,s,8,S,8,T,83,copy";
    assert_eq!(copy(&src, script, &temp.path().join("one"))?.len(), SS);
    Ok(())
}

#[test]
fn survives_existing_slots_and_rejects_overlap_and_ambiguous_selection() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("disk");
    let dst = temp.path().join("out");
    let mut data = disk(SS);
    mbr(&mut data, 7, 32, 32);
    fs::write(&src, &data)?;
    let layout = preview(&src, DOS)?;
    assert_eq!(layout.partitions.len(), 2);
    assert_eq!(layout.partitions[0].order, Some(2));
    assert_eq!(layout.partitions[0].kind, "0x07");
    assert_eq!(layout.geometry.unwrap().ranges[1].start_lba, 64);
    assert!(copy(&src, &format!("{DOS},copy"), &dst).is_err());
    assert!(copy(&src, &format!("{MAC},255,copy"), &dst).is_err());
    assert!(!dst.exists());
    assert_eq!(
        copy(&src, &format!("{DOS},255,copy"), &dst)?,
        &data[64 * SS..128 * SS]
    );
    assert_eq!(fs::read(&src)?, data);
    for (start, count) in [(63, 2), (64, 64), (80, 2), (127, 1), (1, 200)] {
        mbr(&mut data, 7, start, count);
        fs::write(&src, &data)?;
        assert!(preview(&src, DOS).is_err());
    }
    // Existing logical data does not overlap, but the container spans the range.
    mbr(&mut data, 5, 16, 128);
    data[16 * SS..17 * SS].fill(0);
    mbr(&mut data[16 * SS..], 0x83, 1, 15);
    fs::write(&src, &data)?;
    assert!(preview(&src, DOS).is_err());
    fs::write(&src, &data[..63 * SS])?;
    assert!(preview(&src, DOS).is_err());
    Ok(())
}

#[test]
fn explicit_mbr_slot_types_are_temporary_even_for_library_callers() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("disk");
    let dst = temp.path().join("out");
    let mut raw = disk(SS);
    mbr(&mut raw, 7, 16, 64);
    fs::write(&src, &raw)?;
    let script = "partition_i386,advanced,2,type,0x83";
    let row = &preview(&src, script)?.partitions[0];
    assert_eq!((row.order, row.kind.as_str()), (Some(2), "0x83"));
    assert!(row.source.contains("was 0x07"));
    assert!(preview(&src, "partition_i386,advanced,1,type,83").is_err());
    let mut command = parse(script)?;
    let c = Cancel::default();
    assert!(
        command
            .execute(&src, Some(&dst), 1, u64::MAX, &c, |_| panic!())
            .is_err()
    );
    for action in [
        "partition_i386,delete",
        "partition_i386,analyse,backup",
        "partition_i386,advanced,2,boot,rebuildbs,write",
    ] {
        command.operation = parse(action)?.operation;
        assert!(
            command
                .execute(&src, Some(&dst), 1, u64::MAX, &c, |_| panic!())
                .is_err()
        );
        assert!(!dst.exists());
    }
    let mut command = parse(&format!("{script},copy"))?;
    assert!(
        command
            .execute(&src, Some(&dst), 1, 1000, &c, |_| panic!())
            .is_err()
    );
    command.selection = Some(Selection::Type { code: 5 });
    assert!(
        command
            .execute(&src, Some(&dst), 1, u64::MAX, &c, |_| panic!())
            .is_err()
    );
    assert!(!dst.exists());
    assert_eq!(fs::read(&src)?, raw);
    Ok(())
}

fn gpt_disk(dir: &Path) -> io::Result<std::path::PathBuf> {
    let base = dir.join("empty");
    let plan = dir.join("plan");
    let dst = dir.join("disk");
    fs::write(&base, disk(SS))?;
    fs::write(
        &plan,
        r#"{"scheme":"gpt","partitions":[{"offset":65536,"size":32768,"type":"0fc63daf-8483-4772-8e79-3d69d8477de4","name":"volume"}]}"#,
    )?;
    layout_from_file(&base, &plan, &dst, 512, &Cancel::default())?;
    Ok(dst)
}

#[test]
fn gpt_type_is_a_filesystem_hint_and_edits_cannot_cover_metadata() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = gpt_disk(temp.path())?;
    let raw = fs::read(&src)?;
    let layout = preview(&src, "partition_gpt,advanced,1,type,22")?;
    let p = &layout.partitions[0];
    assert_eq!(p.kind, "0fc63daf-8483-4772-8e79-3d69d8477de4");
    assert_eq!(p.name, "volume");
    assert_eq!(p.filesystem.as_deref(), Some("NTFS"));
    assert_eq!(
        preview(&src, GPT)?.partitions[0].filesystem.as_deref(),
        Some("ext4")
    );
    for (first, last) in [(1, 48), (64, 128), (222, 223), (255, 255)] {
        let script = format!("partition_gpt,advanced,addpart,s,{first},S,{last},T,08");
        assert!(preview(&src, &script).is_err(), "{script}");
    }
    assert_eq!(fs::read(&src)?, raw);
    let mut hybrid = raw;
    mbr(&mut hybrid, 0x83, 64, 64);
    fs::write(&src, hybrid)?;
    assert!(preview(&src, GPT).is_err());
    Ok(())
}

fn volume_image() -> Vec<u8> {
    let mut raw = vec![0; 64 * SS];
    let mut volume = boot::fat32(SS, 6);
    for table in [48, 49] {
        boot::put32(&mut volume, SS * table + 12, 0x0fff_ffff);
    }
    let root = &mut volume[50 * SS..];
    for (i, name) in [b"NOTE    TXT", b"\xe5LD     TXT"].iter().enumerate() {
        let entry = &mut root[32 * i..];
        entry[..11].copy_from_slice(*name);
        entry[11] = 0x20;
        boot::put16(entry, 26, i + 3);
        boot::put32(entry, 28, 4);
    }
    root[SS..SS + 4].copy_from_slice(b"note");
    root[2 * SS..2 * SS + 4].copy_from_slice(b"lost");
    raw.extend_from_slice(&volume);
    raw.extend_from_slice(&[0x5a; SS]);
    raw
}

#[test]
fn reader_requires_consistent_type_and_valid_metadata_inside_the_temporary_range() -> io::Result<()>
{
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("disk");
    let mut raw = volume_image();
    fs::write(&src, &raw)?;
    let c = Cancel::default();
    let read = |script: &str| -> io::Result<Vec<(String, bool)>> {
        let mut entries = vec![];
        parse(script)?.execute(&src, None, 0, 0, &c, |event| {
            let Event::Listed(e) = event else { panic!() };
            entries.push((e.path, e.deleted));
            Ok(())
        })?;
        Ok(entries)
    };
    let added = "partition_mac,advanced,addpart,s,64,S,191,T,0d,255";
    assert_eq!(
        read(&format!("{added},list"))?,
        [("/NOTE.TXT".into(), false), ("/_LD.TXT".into(), true)]
    );
    assert_eq!(
        read(&format!("{added},undelete"))?,
        [("/_LD.TXT".into(), true)]
    );
    for script in [
        "partition_mac,advanced,addpart,s,64,S,190,T,0d,list",
        "partition_mac,advanced,addpart,s,64,S,191,T,83,list",
        "partition_mac,advanced,addpart,s,64,S,192,T,0d,boot,list",
    ] {
        assert!(read(script).is_err(), "{script}");
    }
    let deleted = temp.path().join("deleted");
    parse(&format!("{added},undelete,allundelete"))?.execute(
        &src,
        Some(&deleted),
        1,
        4,
        &c,
        |_| Ok(()),
    )?;
    assert_eq!(fs::read(deleted.join("files/_LD.TXT"))?, b"lost");
    assert!(!deleted.join("files/NOTE.TXT").exists());
    assert_eq!(fs::read(&src)?, raw);
    mbr(&mut raw, 0x83, 64, 128);
    raw[64 * SS..65 * SS].fill(0);
    fs::write(&src, &raw)?;
    let typed = "partition_i386,advanced,2,type,0c";
    assert!(read(&format!("{typed},list")).is_err());
    assert!(read("partition_i386,advanced,2,type,07,boot,list").is_err());
    assert!(read("partition_i386,advanced,2,type,01,boot,list").is_err());
    assert_eq!(read(&format!("{typed},boot,list"))?.len(), 2);
    let tree = temp.path().join("copy");
    parse(&format!("{typed},boot,list,filecopy"))?
        .execute(&src, Some(&tree), 2, 8, &c, |_| Ok(()))?;
    assert_eq!(fs::read(tree.join("files/NOTE.TXT"))?, b"note");
    assert_eq!(fs::read(&src)?, raw);
    raw[70 * SS..71 * SS].fill(0);
    fs::write(&src, &raw)?;
    assert!(read(&format!("{typed},boot,list")).is_err());
    Ok(())
}

#[cfg(feature = "cli")]
#[test]
fn positional_scripts_preview_the_extension_and_need_an_explicit_output() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let raw = disk(SS);
    fs::write(temp.path().join("disk"), &raw)?;
    let run = |opts: &[&str], script: &str| {
        Command::new(env!("CARGO_BIN_EXE_rescue"))
            .current_dir(temp.path())
            .args(["--quiet", "--json"])
            .args(opts)
            .args(["/cmd", "disk", script])
            .output()
    };
    let preview = run(&[], GPT)?;
    assert!(preview.status.success(), "{preview:?}");
    let json: serde_json::Value = serde_json::from_slice(&preview.stdout)?;
    let row = &json["partitions"][0];
    assert_eq!(row["order"], 255);
    assert!(row["source"].as_str().unwrap().contains("Rust extension"));
    let script = format!("{GPT},255,copy");
    assert!(!run(&[], &script)?.status.success());
    assert!(!run(&["/d", "out"], GPT)?.status.success());
    assert_eq!(fs::read_dir(temp.path())?.count(), 1);
    assert!(run(&["/d", "out"], &script)?.status.success());
    assert_eq!(fs::read(temp.path().join("out"))?, &raw[64 * SS..128 * SS]);
    assert_eq!(fs::read(temp.path().join("disk"))?, raw);
    Ok(())
}

fn native(src: &Path, script: &str) -> io::Result<(String, Option<Vec<u8>>)> {
    let dir = tempfile::tempdir()?;
    let bin =
        std::env::var_os("REFERENCE_BIN").expect("set REFERENCE_BIN to the upstream src directory");
    let output = Command::new(Path::new(&bin).join("testdisk"))
        .current_dir(dir.path())
        .args(["/safe", "/log", "/cmd"])
        .arg(src)
        .arg(script)
        .output()?;
    let log = fs::read_to_string(dir.path().join("testdisk.log"))?;
    assert!(
        output.status.success() && log.contains("TestDisk exited normally"),
        "{log}"
    );
    let image = dir.path().join("image.dd");
    let bytes = if image.exists() {
        Some(fs::read(image)?)
    } else {
        None
    };
    Ok((log, bytes))
}

#[test]
#[ignore = "requires REFERENCE_BIN with non-interactive TestDisk"]
fn native_addpart_and_type_produce_identical_copies_on_supported_paths() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("raw");
    let dos = temp.path().join("mbr");
    let gpt = gpt_disk(temp.path())?;
    let legacy = temp.path().join("legacy");
    fs::write(&legacy, legacy_labels())?;
    let mut bytes = disk(SS);
    fs::write(&src, &bytes)?;
    mbr(&mut bytes, 7, 16, 64);
    fs::write(&dos, &bytes)?;
    for (i, (image, prefix, label)) in [
        (&src, format!("{MAC},255"), "Linux"),
        (&src, format!("{XBOX},255"), "FATX"),
        (&src, "partition_none,advanced,255,type,22".into(), "NTFS"),
        (&dos, "partition_i386,advanced,2,type,0x83".into(), "Linux"),
        (&gpt, "partition_gpt,advanced,1,type,08".into(), "ext4"),
        (&legacy, "partition_mac,advanced,2,type,83".into(), "Linux"),
        (&legacy, "partition_sun,advanced,0,type,83".into(), "Linux"),
        (&legacy, "partition_xbox,advanced,1,type,01".into(), "FATX"),
    ]
    .into_iter()
    .enumerate()
    {
        let raw = fs::read(image)?;
        let script = format!("{prefix},copy");
        let (log, native_image) = native(image, &script)?;
        let name = log
            .split_once("Change partition type:\n")
            .unwrap()
            .1
            .lines()
            .next()
            .unwrap();
        assert!(name.contains(label), "{name}");
        let rust = copy(image, &script, &temp.path().join(format!("rust-{i}")))?;
        assert!(native_image.as_ref() == Some(&rust), "{script}\n{log}");
        assert_eq!(fs::read(image)?, raw);
    }
    Ok(())
}

#[test]
#[ignore = "requires REFERENCE_BIN with non-interactive TestDisk"]
fn native_cannot_select_a_nonempty_addition_on_extension_paths() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("disk");
    let raw = disk(SS);
    fs::write(&src, &raw)?;
    // Keep the Intel end sector below the C parser's off-by-one maximum.
    let dos = DOS.replace(",S,8,T", ",S,7,T");
    for prefix in [&dos, GPT, SUN] {
        let (log, native_image) = native(&src, &format!("{prefix},255,copy"))?;
        assert!(log.contains("Change partition type:"), "{log}");
        if prefix == SUN {
            assert_eq!(native_image, Some(vec![]));
        } else {
            assert!(
                native_image.is_none() && log.contains("Syntax error in command line: copy"),
                "{log}"
            );
        }
        let layout = preview(&src, prefix)?;
        let p = &layout.partitions[0];
        assert_eq!(p.offset, (64 * SS) as u64);
        assert_eq!(p.size, (if prefix == dos { 63 } else { 64 }) * SS as u64);
        assert!(p.source.contains("Rust extension"));
    }
    assert_eq!(fs::read(&src)?, raw);
    Ok(())
}

// Three labels in one image, with different extents under each forced reader.
fn legacy_labels() -> Vec<u8> {
    let mut data = vec![0; 1200 * SS];
    data[..4].copy_from_slice(b"ER\x02\0");
    for (i, kind, start, count) in [
        (1, "Apple_partition_map", 1u32, 7u32),
        (2, "Apple_HFS", 64, 64),
    ] {
        let p = &mut data[i * SS..];
        p[..2].copy_from_slice(b"PM");
        p[4..8].copy_from_slice(&2u32.to_be_bytes());
        p[8..12].copy_from_slice(&start.to_be_bytes());
        p[12..16].copy_from_slice(&count.to_be_bytes());
        p[48..48 + kind.len()].copy_from_slice(kind.as_bytes());
    }
    data[143] = 2;
    data[436..438].copy_from_slice(&4u16.to_be_bytes());
    data[438..440].copy_from_slice(&8u16.to_be_bytes());
    data[444..448].copy_from_slice(&4u32.to_be_bytes());
    data[448..452].copy_from_slice(&64u32.to_be_bytes());
    data[508..510].copy_from_slice(&0xdabeu16.to_be_bytes());
    let sum = data[..510]
        .as_chunks::<2>()
        .0
        .iter()
        .fold(0, |n, b| n ^ u16::from_be_bytes(*b));
    data[510..512].copy_from_slice(&sum.to_be_bytes());
    data[0x600..0x604].copy_from_slice(b"BRFR");
    data[0x80000..0x80004].copy_from_slice(b"FATX");
    boot::put32(&mut data, 0x80008, 32);
    boot::put32(&mut data, 0x8000c, 1);
    data[64 * SS..128 * SS].fill(3);
    data[128 * SS..192 * SS].fill(4);
    data
}

#[test]
fn legacy_slots_use_the_requested_architecture_and_never_shadow_255() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("disk");
    let mut data = legacy_labels();
    fs::write(&src, &data)?;
    for (scheme, slot, code, start) in [
        ("mac", 2, "83", 64),
        ("sun", 0, "83", 128),
        ("xbox", 1, "01", 1024),
    ] {
        let command = format!("partition_{scheme},advanced,{slot},type,{code}");
        let l = preview(&src, &command)?;
        let row = l.partitions.iter().find(|p| p.order == Some(slot)).unwrap();
        assert_eq!(row.offset, (start * SS) as u64);
        assert_eq!(row.kind, format!("0x{code}"));
    }
    data[4..].fill(0);
    for i in 1..=255u32 {
        let row = &mut data[i as usize * SS..];
        row[..2].copy_from_slice(b"PM");
        row[4..8].copy_from_slice(&255u32.to_be_bytes());
        row[8..12].copy_from_slice(&(256 + i).to_be_bytes());
        row[12..16].copy_from_slice(&1u32.to_be_bytes());
        row[48..57].copy_from_slice(b"Apple_HFS");
    }
    fs::write(&src, &data)?;
    assert_eq!(
        preview(&src, "partition_mac,advanced,255,type,83")?
            .partitions
            .len(),
        255
    );
    let script = "partition_mac,advanced,addpart,s,600,S,700,T,83,255,copy";
    let dst = temp.path().join("out");
    assert!(copy(&src, script, &dst).is_err());
    assert!(!dst.exists());
    Ok(())
}

#[test]
#[ignore = "requires REFERENCE_BIN with non-interactive TestDisk, mkfs.fat and mcopy"]
fn native_list_uses_the_temporary_fat_type_on_a_mislabeled_slot() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("disk");
    let fat = temp.path().join("fat");
    let note = temp.path().join("note");
    fs::File::create(&fat)?.set_len(1440 << 10)?;
    fs::write(&note, b"evidence")?;
    let format = Command::new("mkfs.fat")
        .args(["-F", "12"])
        .arg(&fat)
        .output()?;
    assert!(format.status.success(), "{format:?}");
    let import = Command::new("mcopy")
        .arg("-i")
        .arg(&fat)
        .arg(&note)
        .arg("::NOTE.TXT")
        .output()?;
    assert!(import.status.success(), "{import:?}");
    let mut raw = vec![0; 64 * SS];
    mbr(&mut raw, 0x83, 64, 2880);
    raw.extend_from_slice(&fs::read(fat)?);
    fs::write(&src, &raw)?;
    let script = "partition_i386,advanced,2,type,01,list,recursive,fullpathname";
    let (log, output) = native(&src, script)?;
    assert!(output.is_none());
    let mut entries = vec![];
    parse(script)?.execute(&src, None, 0, 0, &Cancel::default(), |event| {
        let Event::Listed(entry) = event else {
            panic!()
        };
        entries.push((entry.path, entry.size));
        Ok(())
    })?;
    assert_eq!(entries, [("/NOTE.TXT".to_owned(), 8)]);
    let row = log
        .lines()
        .find(|line| line.ends_with(&entries[0].0))
        .unwrap();
    assert_eq!(row.split_whitespace().nth(4), Some("8"));
    assert_eq!(fs::read(src)?, raw);
    Ok(())
}

#[test]
#[ignore = "requires REFERENCE_BIN with non-interactive TestDisk"]
fn native_mac_type_does_not_set_the_fat32_root_directory_flag() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("disk");
    let raw = volume_image();
    fs::write(&src, &raw)?;
    let script = "partition_mac,advanced,addpart,s,64,S,191,T,0d,255,list,fullpathname";
    let (log, output) = native(&src, script)?;
    assert!(output.is_none());
    // partmac.c sets part_type_mac only. fat_dir.c:386 checks upart_type
    // and falls back to the zero-length FAT12/16 fixed root.
    assert!(
        log.contains("DOS_FAT_32") && log.contains("Directory /"),
        "{log}"
    );
    assert!(!log.contains("NOTE.TXT"), "{log}");
    let mut entries = vec![];
    parse(script)?.execute(&src, None, 0, 0, &Cancel::default(), |event| {
        let Event::Listed(entry) = event else {
            panic!()
        };
        entries.push(entry.path);
        Ok(())
    })?;
    assert_eq!(entries, ["/NOTE.TXT", "/_LD.TXT"]);
    assert_eq!(fs::read(src)?, raw);
    Ok(())
}
