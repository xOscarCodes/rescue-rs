use rescue::{Cancel, disk::*};
use std::{fs, io};

fn put32(b: &mut [u8], pos: usize, x: u32) {
    b[pos..pos + 4].copy_from_slice(&x.to_le_bytes())
}
fn put64(b: &mut [u8], pos: usize, x: u64) {
    b[pos..pos + 8].copy_from_slice(&x.to_le_bytes())
}
fn fixture(ss: usize) -> Vec<u8> {
    let mut v = vec![0u8; 128 * ss];
    let mut table = vec![0u8; 128 * 128];
    table[0..16].fill(0x42);
    table[16..32].fill(0x77);
    put64(&mut table, 32, 40);
    put64(&mut table, 40, 59);
    for (i, c) in "Recovery".encode_utf16().enumerate() {
        table[56 + 2 * i..58 + 2 * i].copy_from_slice(&c.to_le_bytes())
    }
    let mut h = vec![0u8; ss];
    h[..8].copy_from_slice(b"EFI PART");
    put32(&mut h, 8, 0x10000);
    put32(&mut h, 12, 92);
    put64(&mut h, 24, 127);
    put64(&mut h, 32, 1);
    put64(&mut h, 40, 34);
    put64(&mut h, 48, 94);
    let at = 127 * ss - table.len();
    put64(&mut h, 72, (at / ss) as u64);
    put32(&mut h, 80, 128);
    put32(&mut h, 84, 128);
    put32(&mut h, 88, crc32fast::hash(&table));
    let crc = crc32fast::hash(&h[..92]);
    put32(&mut h, 16, crc);
    v[at..127 * ss].copy_from_slice(&table);
    v[127 * ss..].copy_from_slice(&h);
    v[40 * ss..60 * ss].fill(0xab);
    v
}
#[test]
fn gpt_recovers_from_backup_without_touching_source() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let c = Cancel::default();
    for ss in [512usize, 4096] {
        let image = d.path().join(format!("{ss}.img"));
        let dst = image.with_extension("fixed");
        let bytes = fixture(ss);
        fs::write(&image, &bytes)?;
        let layout = inspect(&image, ss as u32, false, &c)?;
        assert_eq!(layout.scheme, "GPT");
        let p = &layout.partitions[0];
        assert_eq!(p.source, "backup GPT");
        assert_eq!(p.name, "Recovery");
        assert_eq!(p.size, 20 * ss as u64);
        assert!(repair_gpt(&image, &image, ss as u32, &c).is_err());
        repair_gpt(&image, &dst, ss as u32, &c)?;
        let updated = inspect(&dst, ss as u32, false, &c)?;
        assert_eq!(updated.partitions[0].source, "primary GPT");
        assert!(updated.warnings.is_empty());
        assert!(repair_gpt(&dst, &image.with_extension("second"), ss as u32, &c).is_err());
        let export_path = image.with_extension("partition");
        let digest = export(&image, &export_path, p.offset, p.size, &c)?;
        assert_eq!(digest.len(), 64);
        assert_eq!(fs::read(&export_path)?, vec![0xab; 20 * ss]);
        assert!(export(&image, &export_path, 0, p.size, &c).is_err());
        assert_eq!(fs::read(&image)?, bytes);
        for corrupt in [127 * ss + 16, 127 * ss - 1] {
            let mut damaged = bytes.clone();
            damaged[corrupt] ^= 1;
            fs::write(&image, damaged)?;
            assert_ne!(inspect(&image, ss as u32, false, &c)?.scheme, "GPT");
            assert!(repair_gpt(&image, &image.with_extension("bad"), ss as u32, &c).is_err());
        }
    }
    Ok(())
}
fn mbr_entry(b: &mut [u8], at: usize, kind: u8, start: u32, n: u32) {
    b[at + 4] = kind;
    put32(b, at + 8, start);
    put32(b, at + 12, n)
}
#[test]
fn extended_partitions_cycle_and_deep_search() -> io::Result<()> {
    let mut v = vec![0; 512 * 128];
    for i in [0, 2, 16, 40] {
        v[512 * i + 510..512 * i + 512].copy_from_slice(&[85, 170])
    }
    mbr_entry(&mut v, 446, 15, 2, 60);
    mbr_entry(&mut v, 512 * 2 + 446, 7, 1, 12);
    mbr_entry(&mut v, 512 * 2 + 462, 15, 14, 46);
    mbr_entry(&mut v, 512 * 16 + 446, 7, 1, 10);
    mbr_entry(&mut v, 512 * 16 + 462, 15, 14, 46);
    let boot = &mut v[512 * 40..];
    boot[3..11].copy_from_slice(b"NTFS    ");
    boot[12] = 2;
    boot[13] = 1;
    put64(boot, 40, 31);
    put64(boot, 48, 4);
    let d = tempfile::tempdir()?;
    let image = d.path().join("disk.img");
    fs::write(&image, v)?;
    let l = inspect(&image, 512, true, &Cancel::default())?;
    assert_eq!(l.scheme, "MBR");
    assert_eq!(
        l.partitions.iter().map(|p| p.offset).collect::<Vec<_>>(),
        [3 * 512, 17 * 512, 40 * 512]
    );
    assert_eq!(l.partitions[2].filesystem.as_deref(), Some("NTFS"));
    assert!(l.warnings.iter().any(|w| w.contains("Cyclic")));
    assert!(inspect(&image, 123, false, &Cancel::default()).is_err());
    Ok(())
}

#[test]
fn fat12_only_restores_free_clusters() -> io::Result<()> {
    use rescue::fat::*;
    let d = tempfile::tempdir()?;
    let image = d.path().join("fat");
    let dst = d.path().join("restored");
    let cancel = Cancel::default();
    let mut b = vec![0u8; 128 * 512];
    b[510..512].copy_from_slice(&[85, 170]);
    b[12] = 2;
    b[13] = 1;
    b[14] = 1;
    b[16] = 2;
    b[17] = 16;
    b[19] = 128;
    b[21] = 0xf8;
    b[22] = 1;
    let entry = 3 * 512;
    b[entry..entry + 11].copy_from_slice(b"\xe5ICTURE JPG");
    b[entry + 11] = 0x20;
    b[entry + 26] = 2;
    put32(&mut b, entry + 28, 700);
    b[4 * 512..4 * 512 + 700].fill(0x42);
    fs::write(&image, &b)?;
    let mut items = vec![];
    deleted(&image, 0, &cancel, |f| items.push(f))?;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].name, "_ICTURE.JPG");
    assert!(items[0].contiguous_free);
    undelete(&image, 0, entry as u64, &dst, &cancel)?;
    assert_eq!(fs::read(&dst)?, vec![0x42; 700]);
    b[2 * 512 + 4] = 0xf0;
    fs::write(&image, &b)?;
    let other = d.path().join("occupied");
    assert!(undelete(&image, 0, entry as u64, &other, &cancel).is_err());
    assert!(!other.exists());
    Ok(())
}

#[test]
fn warn_about_volume_larger_than_partition() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let image = d.path().join("mbr.img");
    let mut b = vec![0; 512 * 64];
    b[510..512].copy_from_slice(&[85, 170]);
    mbr_entry(&mut b, 446, 7, 1, 4);
    b[1022..1024].copy_from_slice(&[85, 170]);
    b[515..523].copy_from_slice(b"NTFS    ");
    b[524] = 2;
    b[525] = 1;
    put64(&mut b, 512 + 40, 30);
    put64(&mut b, 512 + 48, 3);
    fs::write(&image, b)?;
    let layout = inspect(&image, 512, false, &Cancel::default())?;
    assert_eq!(layout.partitions[0].size, 2048);
    assert!(layout.warnings.iter().any(|s| s.contains("larger than")));
    Ok(())
}

#[test]
fn rebuild_selected_volumes_and_restore_missing_backup() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let cancel = Cancel::default();
    for ss in [512usize, 4096] {
        let mut bytes = vec![0; ss * 256];
        bytes[..446].fill(0x23);
        for lba in [40, 56, 96, 232] {
            let b = &mut bytes[lba * ss..];
            b[3..11].copy_from_slice(b"NTFS    ");
            b[11..13].copy_from_slice(&(ss as u16).to_le_bytes());
            b[13] = 1;
            put64(b, 40, 31);
            put64(b, 48, 7);
            b[510..512].copy_from_slice(&[85, 170]);
        }
        let input = d.path().join(format!("disk-{ss}"));
        fs::write(&input, &bytes)?;
        let stride = ss as u64;
        let order = [96 * stride, 40 * stride];
        for kind in [Table::Gpt, Table::Mbr] {
            let dst = input.with_extension(format!("{kind:?}"));
            for bad in [
                vec![],
                vec![1],
                vec![0],
                vec![40 * stride, 56 * stride],
                vec![40 * stride, 40 * stride],
                vec![232 * stride],
                vec![u64::MAX],
            ] {
                assert!(rebuild(&input, &dst, ss as u32, kind, &bad, &cancel).is_err());
                assert!(!dst.exists());
            }
            rebuild(&input, &dst, ss as u32, kind, &order, &cancel)?;
            assert!(rebuild(&input, &dst, ss as u32, kind, &order, &cancel).is_err());
            let layout = inspect(&dst, ss as u32, false, &cancel)?;
            assert_eq!(
                layout
                    .partitions
                    .iter()
                    .map(|p| p.offset)
                    .collect::<Vec<_>>(),
                [40 * stride, 96 * stride]
            );
            let mut result = fs::read(&dst)?;
            assert_eq!(result[..446], bytes[..446]);
            assert_eq!(result[40 * ss..128 * ss], bytes[40 * ss..128 * ss]);
            assert!(layout.warnings.is_empty());
            if kind == Table::Gpt {
                let backup = dst.with_extension("backup");
                let recovered = dst.with_extension("recovered");
                result[255 * ss - 16384..].fill(0);
                fs::write(&backup, result)?;
                repair_gpt(&backup, &recovered, ss as u32, &cancel)?;
                assert_eq!(fs::read(&recovered)?, fs::read(&dst)?);
                assert!(
                    rebuild(
                        &backup,
                        &input.with_extension("wrong"),
                        ss as u32,
                        Table::Mbr,
                        &order,
                        &cancel
                    )
                    .is_err()
                );
            }
        }
        assert_eq!(fs::read(&input)?, bytes);
    }
    Ok(())
}

#[test]
fn nonstandard_gpt_is_visible_but_cannot_be_a_repair_donor() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let image = d.path().join("image");
    let dst = d.path().join("output");
    let c = Cancel::default();
    for (revision, count, warning) in [(0x10000, 1, "16384"), (0x20000, 128, "revision")] {
        let mut bytes = fixture(512);
        let (disk, h) = bytes.split_at_mut(127 * 512);
        put32(h, 8, revision);
        put32(h, 80, count);
        put32(
            h,
            88,
            crc32fast::hash(&disk[95 * 512..95 * 512 + 128 * count as usize]),
        );
        put32(h, 16, 0);
        let crc = crc32fast::hash(&h[..92]);
        put32(h, 16, crc);
        fs::write(&image, &bytes)?;
        let l = inspect(&image, 512, false, &c)?;
        assert_eq!(l.scheme, "GPT");
        assert!(l.warnings.iter().any(|msg| msg.contains(warning)));
        assert!(repair_gpt(&image, &dst, 512, &c).is_err());
        assert!(!dst.exists());
        assert_eq!(fs::read(&image)?, bytes);
    }
    Ok(())
}
