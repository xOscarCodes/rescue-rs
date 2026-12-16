use super::Device;
use std::{fs, path::Path};

fn field(dir: &Path, name: &str) -> String {
    fs::read_to_string(dir.join(name))
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn parse(dir: &Path) -> Option<Device> {
    let name = dir.file_name()?.to_str()?;
    if !name
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || b"._-!".contains(&c))
        || name.starts_with('.')
        || dir.join("partition").exists()
        || ["loop", "ram", "zram", "dm-", "md", "sr"].iter().any(|p| {
            name.strip_prefix(p)
                .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit()))
        })
    {
        return None;
    }
    // The sysfs size is always in units of 512, including 4Kn disks.
    let size = field(dir, "size").parse::<u64>().ok()?.checked_mul(512)?;
    let sector = field(dir, "queue/logical_block_size").parse().ok()?;
    let model = format!(
        "{} {}",
        field(dir, "device/vendor"),
        field(dir, "device/model")
    );
    let removable = match field(dir, "removable").as_str() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    };
    let id = ["dev", "diskseq", "device/wwid", "device/serial"]
        .map(|n| field(dir, n))
        .join("\0");
    Device::from_metadata(
        Path::new("/dev").join(name),
        size,
        sector,
        &model,
        removable,
        &id,
    )
}

#[cfg(target_os = "linux")]
pub(super) fn enumerate(cancel: &crate::Cancel) -> std::io::Result<Vec<Device>> {
    use std::os::unix::fs::FileTypeExt;
    let mut disks = vec![];
    for entry in fs::read_dir("/sys/class/block")? {
        cancel.check()?;
        if let Some(disk) = parse(&entry?.path())
            && disk
                .path
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_block_device())
        {
            disks.push(disk);
        }
    }
    Ok(disks)
}

#[cfg(target_os = "linux")]
pub(super) fn check_destination(disk: &Device, parent: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let id = parent.metadata()?.dev();
    let major = ((id >> 8) & 0xfff) | ((id >> 32) & 0xfffff000);
    let minor = (id & 0xff) | ((id >> 12) & 0xffffff00);
    let node = Path::new("/sys/dev/block").join(format!("{major}:{minor}"));
    let source = Path::new("/sys/class/block")
        .join(disk.path.file_name().unwrap())
        .canonicalize()?;
    // Physical volumes, partitions, and device-mapper or RAID slaves.
    let mut pending = vec![node];
    let mut seen = std::collections::HashSet::new();
    while let Some(next) = pending.pop() {
        if !next.try_exists()? {
            continue;
        }
        let canonical = next.canonicalize()?;
        if canonical.starts_with(&source) {
            return Err(crate::invalid("destination uses the selected disk"));
        }
        if seen.insert(canonical.clone()) {
            let slaves = canonical.join("slaves");
            if slaves.try_exists()? {
                for slave in slaves.read_dir()? {
                    pending.push(slave?.path());
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sysfs_sectors_allocation_and_filtering() {
        let temp = tempfile::tempdir().unwrap();
        let s = temp.path().join("nvme0n1");
        fs::create_dir_all(s.join("queue")).unwrap();
        fs::write(s.join("queue/logical_block_size"), "4096\n").unwrap();
        fs::write(s.join("size"), "2048\n").unwrap();
        let d = parse(&s).unwrap();
        assert_eq!(d.path, Path::new("/dev/nvme0n1"));
        assert_eq!((d.size, d.sector_size), (1048576, 4096));
        fs::write(s.join("partition"), "1").unwrap();
        assert!(parse(&s).is_none());
        fs::remove_file(s.join("partition")).unwrap();
        let loopdev = temp.path().join("loop0");
        fs::rename(&s, &loopdev).unwrap();
        assert!(parse(&loopdev).is_none());
    }
}
