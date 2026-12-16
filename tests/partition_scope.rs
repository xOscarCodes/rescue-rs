//! A scan window may cover only part of a volume. An explicitly selected
//! partition, by contrast, must also contain the allocation map.
use rescue::{Cancel, Event, Options, photorec_cmd, run};
use std::{fs, io, path::Path};
#[allow(dead_code)]
#[path = "common/boot.rs"]
mod boot;
#[allow(dead_code)]
#[path = "common/ext_cmd.rs"]
mod ext;

const BASE: usize = 1024;
const SS: usize = 512;

fn disk(allocated: bool, blocks: u8) -> Vec<u8> {
    use boot::{put32, put64};
    let mut vol = boot::exfat(SS);
    put64(&mut vol, 64, 2);
    boot::exfat_checksum(&mut vol, SS);
    vol.copy_within(0..12 * SS, 12 * SS);
    put32(&mut vol, 24 * SS + 8, 0);
    put32(&mut vol, 24 * SS + 4 * 66, u32::MAX as usize);
    vol[26 * SS] = 0x81;
    put32(&mut vol, 26 * SS + 20, 66);
    put64(&mut vol, 26 * SS + 24, 13);
    vol[27 * SS..27 * SS + 198].copy_from_slice(&ext::bmp());
    // Cluster 66 is outside the 32-sector table slot but inside the image.
    vol[89 * SS] = if allocated { 6 } else { 2 };
    vol[89 * SS + 8] = 1;
    let mut b = vec![0; BASE];
    b[510..512].copy_from_slice(&[0x55, 0xaa]);
    b[450] = 7;
    b[454] = 2;
    b[458] = blocks;
    b.extend(vol);
    b
}

fn hits(path: &Path, opts: &Options) -> io::Result<Vec<u64>> {
    let mut files = Vec::new();
    run(path, None, opts, &Cancel::default(), |event| {
        if let Event::Found(f) = event {
            files.push(f.offset);
        }
    })?;
    Ok(files)
}

fn resolved(path: &Path) -> io::Result<Options> {
    photorec_cmd::parse("partition_i386,1,fileopt,everything,disable,bmp,enable,freespace,search")?
        .resolve(path, 512, &Cancel::default())
}

#[test]
fn out_of_partition_bitmap_can_neither_select_nor_hide_files() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let image = dir.path().join("case");
    let expected = vec![(BASE + 27 * SS) as u64];
    for allocated in [false, true] {
        fs::write(&image, disk(allocated, 32))?;
        assert!(hits(&image, &resolved(&image)?).is_err());
        // Native --length deliberately clips the scan window while retaining
        // the full backing filesystem for bitmap reads.
        let window = Options {
            formats: vec!["bmp".into()],
            offset: BASE as u64,
            length: Some(32 * 512),
            unallocated: true,
            ..Default::default()
        };
        let found = hits(&image, &window)?;
        assert_eq!(found, if allocated { vec![] } else { expected.clone() });
        fs::write(&image, disk(allocated, 128))?;
        assert_eq!(hits(&image, &resolved(&image)?)?, found);
    }
    Ok(())
}

#[test]
fn changed_source_and_widened_range_fail_before_creating_output() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let image = dir.path().join("case");
    let dst = dir.path().join("dest");
    fs::write(&image, disk(false, 128))?;
    let opts = resolved(&image)?;
    let mut widened = opts.clone();
    widened.offset = 0;
    assert!(run(&image, Some(&dst), &widened, &Cancel::default(), |_| {}).is_err());
    assert!(!dst.exists());
    fs::rename(&image, dir.path().join("old"))?;
    let mut new = disk(true, 128);
    new.extend_from_slice(&[0; 512]);
    fs::write(&image, new)?;
    assert!(run(&image, Some(&dst), &opts, &Cancel::default(), |_| {}).is_err());
    assert!(!dst.exists());
    Ok(())
}
