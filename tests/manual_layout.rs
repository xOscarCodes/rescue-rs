use rescue::{
    Cancel,
    disk::{Table, inspect, layout_from_file, rebuild},
};
use serde_json::{Value, json};
use std::{fs, io, process::Command};

const EFI: &str = "C12A7328-F81F-11D2-BA4B-00A0C93EC93B";
const LINUX: &str = "0fc63daf-8483-4772-8e79-3d69d8477de4";
const NAME: &str = "Data 日本語 🦀";

// Raw payloads with no filesystem headers. Leave clear gaps for EBRs.
fn image(ss: usize) -> Vec<u8> {
    let mut v = vec![0; 512 * ss];
    v[..446].fill(0x76);
    v[512..ss].fill(0x55);
    for i in [64, 192, 320] {
        v[ss * i..ss * (i + 64)].fill(i as u8);
    }
    v
}

fn mbr(ss: usize) -> Value {
    json!({"scheme":"mbr","partitions":[
        {"offset":320*ss, "size":64*ss, "type":"82", "logical":true},
        {"offset":64*ss, "size":64*ss, "type":"0xEF", "active":true},
        {"offset":192*ss, "size":64*ss, "type":"83", "logical":true}
    ]})
}

fn gpt(ss: usize) -> Value {
    json!({"scheme":"gpt","partitions":[
        {"offset":192*ss,"size":64*ss,"type":LINUX,"name":NAME},
        {"offset":64*ss,"size":64*ss,"type":EFI}
    ]})
}

#[test]
fn raw_mbr_sorted_logicals_and_gpt_roundtrip() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let plan = temp.path().join("layout.json");
    let cancel = Cancel::default();
    for ss in [512, 1024, 2048, 4096] {
        let src = temp.path().join(format!("{ss}.raw"));
        let dos = src.with_extension("dos");
        let guid = src.with_extension("gpt");
        let bytes = image(ss);
        let sector = ss as u32;
        fs::write(&src, &bytes)?;
        // Selection by signature still refuses unidentified data.
        assert!(rebuild(&src, &dos, sector, Table::Mbr, &[64 * ss as u64], &cancel).is_err());
        let raw = mbr(ss).to_string();
        fs::write(&plan, &raw)?;
        let table = layout_from_file(&src, &plan, &dos, sector, &cancel)?;
        assert_eq!(fs::read_to_string(&plan)?, raw);
        assert_eq!(table.scheme, "MBR");
        assert_eq!(table.partitions.len(), 3);
        for (p, (start, kind, source)) in table.partitions.iter().zip([
            (64, "0xef", "MBR"),
            (192, "0x83", "EBR"),
            (320, "0x82", "EBR"),
        ]) {
            assert_eq!(p.offset, (start * ss) as u64);
            assert_eq!(p.size, (64 * ss) as u64);
            assert_eq!(p.kind, kind);
            assert_eq!(p.source, source);
            assert!(p.filesystem.is_none());
        }
        let mut out = fs::read(&dos)?;
        assert_eq!(out[446], 0x80);
        for start in [0, 191, 319] {
            let base = start * ss;
            assert_eq!(&out[base + 510..base + 512], &[0x55, 0xaa]);
            out[base + 446..base + 512].fill(0);
        }
        assert_eq!(out, bytes);

        fs::write(&plan, gpt(ss).to_string())?;
        let table = layout_from_file(&src, &plan, &guid, sector, &cancel)?;
        assert_eq!(table.scheme, "GPT");
        assert!(table.warnings.is_empty());
        assert_eq!(table.partitions.len(), 2);
        assert_eq!(table.partitions[0].kind, EFI.to_ascii_lowercase());
        assert_eq!(table.partitions[1].kind, LINUX);
        assert_eq!(table.partitions[1].name, NAME);
        let mut out = fs::read(&guid)?;
        assert_eq!(&out[..446], &bytes[..446]);
        assert_eq!(&out[512..ss], &bytes[512..ss]);
        assert_eq!(out[450], 0xee);
        let range = 2 * ss + 16384..out.len() - ss - 16384;
        assert_eq!(&out[range.clone()], &bytes[range]);
        assert_eq!(
            &out[2 * ss..2 * ss + 16384],
            &out[out.len() - ss - 16384..out.len() - ss]
        );
        assert_ne!(
            &out[2 * ss + 16..2 * ss + 32],
            &out[2 * ss + 144..2 * ss + 160]
        );
        // Destroy only the primary header in a separate throwaway copy.
        let broken = src.with_extension("damaged");
        out[ss] = 0;
        fs::write(&broken, out)?;
        let backup = inspect(&broken, sector, false, &cancel)?;
        assert_eq!(backup.partitions[1].source, "backup GPT");
        assert_eq!(backup.partitions[1].name, NAME);
        assert_eq!(fs::read(&src)?, bytes);
    }
    Ok(())
}

#[test]
fn rejects_invalid_plans_and_table_collisions() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("disk.img");
    let map = temp.path().join("plan.json");
    let dst = temp.path().join("new.img");
    let bytes = image(512);
    fs::write(&src, &bytes)?;
    let run = |text: &str| -> io::Result<()> {
        fs::write(&map, text)?;
        assert!(
            layout_from_file(&src, &map, &dst, 512, &Cancel::default()).is_err(),
            "accepted {text}"
        );
        assert!(!dst.exists());
        Ok(())
    };
    for text in [
        "",
        "{}",
        "[]",
        r#"{"scheme":"gpt","partitions":[]}"#,
        r#"{"scheme":0,"partitions":[{"offset":512,"size":512,"type":"07"}]}"#,
        r#"{"scheme":"mbr","partitions":[[512,512,"07",false,false]]}"#,
        r#"{"scheme":"mbr","partitions":[{"offset":512,"size":512,"type":"07","type":"83"}]}"#,
        r#"{"scheme":"mbr","scheme":"mbr","partitions":[{"offset":512,"size":512,"type":"07"}]}"#,
        r#"{"scheme":"mbr","partitions":[{"offset":512,"size":512,"type":"07"}],"output":"other"}"#,
        r#"{"scheme":"mbr","partitions":[{"offset":512,"size":512,"type":"07","name":"GPT only"}]}"#,
        r#"{"scheme":"mbr","partitions":[{"offset":512,"size":512,"type":"07"}]}{}"#,
    ] {
        run(text)?;
    }
    run(&format!("{}{}", mbr(512), " ".repeat(256 * 1024)))?;
    let excess: Vec<_> = (34..163)
        .map(|n| json!({"offset":n*512,"size":512,"type":EFI}))
        .collect();
    run(&json!({"scheme":"gpt","partitions":excess}).to_string())?;
    for kind in ["00", "05", "0f", "85", "ee", "1", "+7", "0x100", "xz", " 7"] {
        let mut t = mbr(512);
        t["partitions"][0]["type"] = json!(kind);
        run(&t.to_string())?;
    }
    for (key, value) in [
        ("offset", json!(0)),
        ("offset", json!(1)),
        ("offset", json!(u64::MAX - 511)),
        ("offset", json!(127 * 512)),
        ("offset", json!(128 * 512)),
        ("offset", json!(129 * 512)),
        ("offset", json!(449 * 512)),
        ("size", json!(0)),
        ("size", json!(-1)),
        ("size", json!("512")),
        ("size", json!(512.0)),
        ("size", json!(511)),
        ("size", json!(u64::MAX - 511)),
        ("active", json!(true)),
        ("type", json!(7)),
    ] {
        let mut t = mbr(512);
        t["partitions"][0][key] = value;
        run(&t.to_string())?;
    }
    for (key, value) in [
        ("offset", json!(33 * 512)),
        ("offset", json!(416 * 512)),
        ("offset", json!(70 * 512)),
        ("type", json!("00000000-0000-0000-0000-000000000000")),
        ("type", json!(EFI.replace('-', ""))),
        ("type", json!("0123456-789ab-cdef-0123-456789abcdef")),
        ("type", json!("07")),
        ("name", json!("x\0")),
        ("name", json!("\u{202e}")),
        ("name", json!("🦀".repeat(19))),
        ("logical", json!(false)),
        ("active", json!(false)),
    ] {
        let mut t = gpt(512);
        t["partitions"][0][key] = value;
        run(&t.to_string())?;
    }
    assert_eq!(fs::read(&src)?, bytes);
    Ok(())
}

#[test]
fn gpt_all_slots_and_exact_usable_limits() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("disk.img");
    let map = temp.path().join("plan.json");
    let dst = temp.path().join("new.img");
    fs::write(&src, vec![0; 512 * (34 + 128 + 33)])?;
    let name = "🦀".repeat(18);
    let entries: Vec<_> = (34..162)
        .map(|n| json!({"offset":n*512,"size":512,"type":EFI,"name":name}))
        .collect();
    fs::write(
        &map,
        json!({"scheme":"gpt","partitions":entries}).to_string(),
    )?;
    let table = layout_from_file(&src, &map, &dst, 512, &Cancel::default())?;
    assert_eq!(table.partitions.len(), 128);
    assert_eq!(table.partitions[127].name, name);
    assert_eq!(table.partitions[127].offset, 161 * 512);
    Ok(())
}

#[test]
fn no_clobber_cancel_inconsistent_filesystem_and_gpt_refusal() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("disk.img");
    let map = temp.path().join("plan.json");
    let dst = temp.path().join("new.img");
    let cancel = Cancel::default();
    let mut bytes = image(512);
    fs::write(&src, &bytes)?;
    let plan = mbr(512).to_string();
    fs::write(&map, &plan)?;
    for existing in [&src, &map] {
        assert!(layout_from_file(&src, &map, existing, 512, &cancel).is_err());
    }
    assert_eq!(fs::read_to_string(&map)?, plan);
    assert_eq!(fs::read(&src)?, bytes);
    let stopped = Cancel::default();
    stopped.cancel();
    assert!(layout_from_file(&src, &map, &dst, 512, &stopped).is_err());
    assert!(layout_from_file(&src, &map, &dst, 513, &cancel).is_err());
    // GPT signatures at a different sector size, even with bad CRCs.
    bytes[4096..4104].copy_from_slice(b"EFI PART");
    fs::write(&src, &bytes)?;
    assert!(layout_from_file(&src, &map, &dst, 512, &cancel).is_err());
    bytes[4096..4104].fill(0);
    bytes[450] = 0xee;
    bytes[510..512].copy_from_slice(&[0x55, 0xaa]);
    fs::write(&src, &bytes)?;
    assert!(layout_from_file(&src, &map, &dst, 512, &cancel).is_err());
    bytes[446..512].fill(0);
    // The staged inspector notices an NTFS geometry larger than the plan.
    let b = &mut bytes[64 * 512..65 * 512];
    b.fill(0);
    b[3..11].copy_from_slice(b"NTFS    ");
    b[11..13].copy_from_slice(&512u16.to_le_bytes());
    b[13] = 1;
    b[40..48].copy_from_slice(&127u64.to_le_bytes());
    b[48..56].copy_from_slice(&4u64.to_le_bytes());
    b[510..512].copy_from_slice(&[0x55, 0xaa]);
    fs::write(&src, &bytes)?;
    let err = layout_from_file(&src, &map, &dst, 512, &cancel).unwrap_err();
    assert!(err.to_string().contains("larger than"), "{err}");
    assert_eq!(fs::read(&src)?, bytes);
    assert!(!dst.exists());
    assert_eq!(fs::read_dir(temp.path())?.count(), 2);
    Ok(())
}

#[test]
#[ignore = "requires sfdisk with --sector-size on PATH"]
fn external_reader_checks_both_schemes() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let map = temp.path().join("plan.json");
    for ss in [512, 4096] {
        let src = temp.path().join(format!("{ss}.img"));
        fs::write(&src, image(ss))?;
        for (scheme, plan) in [("dos", mbr(ss)), ("gpt", gpt(ss))] {
            let dst = src.with_extension(scheme);
            fs::write(&map, plan.to_string())?;
            layout_from_file(&src, &map, &dst, ss as u32, &Cancel::default())?;
            let read = Command::new("sfdisk")
                .args(["--sector-size", &ss.to_string(), "--json"])
                .arg(&dst)
                .output()?;
            assert!(
                read.status.success(),
                "{}",
                String::from_utf8_lossy(&read.stderr)
            );
            let result: Value = serde_json::from_slice(&read.stdout)?;
            let tab = &result["partitiontable"];
            assert_eq!(tab["label"], scheme);
            assert_eq!(tab["sectorsize"], ss);
            let parts = tab["partitions"].as_array().unwrap();
            if scheme == "dos" {
                assert_eq!(parts.len(), 4);
                assert_eq!(parts[0]["bootable"], true);
                for (p, (start, size, kind)) in parts.iter().zip([
                    (64, 64, "ef"),
                    (191, 193, "f"),
                    (192, 64, "83"),
                    (320, 64, "82"),
                ]) {
                    assert_eq!(p["start"], start);
                    assert_eq!(p["size"], size);
                    assert_eq!(p["type"], kind);
                }
            } else {
                assert_eq!(parts.len(), 2);
                assert_eq!(parts[0]["type"], EFI);
                assert_eq!(parts[0]["start"], 64);
                assert_eq!(parts[1]["type"], LINUX.to_ascii_uppercase());
                assert_eq!(parts[1]["start"], 192);
                assert_eq!(parts[1]["size"], 64);
                assert_eq!(parts[1]["name"], NAME);
                assert_ne!(parts[0]["uuid"], parts[1]["uuid"]);
            }
        }
    }
    Ok(())
}
