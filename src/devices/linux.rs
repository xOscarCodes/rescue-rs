use super::Device;
use std::{fs, path::Path};

fn field(dir: &Path, name: &str) -> String {
    fs::read_to_string(dir.join(name))
        .unwrap_or_default()
        .trim()
        .to_owned()
}

// Linux dev_t splits both fields across the low and high words.
fn number(id: u64) -> String {
    let major = ((id >> 8) & 0xfff) | ((id >> 32) & 0xfffff000);
    let minor = (id & 0xff) | ((id >> 12) & 0xffffff00);
    format!("{major}:{minor}")
}

fn parse(dir: &Path, node_rdev: u64) -> Option<Device> {
    let name = dir.file_name()?.to_str()?;
    if !name
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || b"._-!".contains(&c))
        || name.starts_with('.')
        || dir.join("partition").try_exists().ok()?
        || ["loop", "ram", "zram", "dm-", "md", "sr"].iter().any(|p| {
            name.strip_prefix(p)
                .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit()))
        })
    {
        return None;
    }
    // A stale node or a differently mapped /dev must not inherit a
    // permission for the disk advertised by sysfs under the same name.
    let dev = field(dir, "dev");
    if dev != number(node_rdev) {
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
    let mut wwid = field(dir, "device/wwid");
    if wwid.is_empty() {
        wwid = field(dir, "wwid"); // NVMe namespace
    }
    let id = [
        dev,
        field(dir, "diskseq"),
        wwid,
        field(dir, "device/serial"),
    ]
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
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let mut disks = vec![];
    for entry in fs::read_dir("/sys/class/block")? {
        cancel.check()?;
        let entry = entry?;
        let node = Path::new("/dev").join(entry.file_name());
        if let Ok(meta) = node.symlink_metadata()
            && meta.file_type().is_block_device()
            && let Some(disk) = parse(&entry.path(), meta.rdev())
        {
            disks.push(disk);
        }
    }
    Ok(disks)
}

#[cfg(target_os = "linux")]
pub(crate) fn check_block_destination(source: u64, destination: u64) -> std::io::Result<()> {
    let sysfs = Path::new("/sys/dev/block");
    let input = sysfs.join(number(source));
    let output = sysfs.join(number(destination));
    // A filesystem such as tmpfs need not have a backing block device.
    if !output.try_exists()? {
        return Ok(());
    }
    check_tree(&input, &output)
}

#[cfg(target_os = "linux")]
fn check_tree(source: &Path, node: &Path) -> std::io::Result<()> {
    if !backing_devices(source)?.is_disjoint(&backing_devices(node)?) {
        return Err(crate::invalid("destination uses the selected disk"));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn backing_devices(node: &Path) -> std::io::Result<std::collections::HashSet<std::path::PathBuf>> {
    // Physical volumes, partitions, and device-mapper or RAID slaves.
    let mut pending = vec![node.to_owned()];
    let mut seen = std::collections::HashSet::new();
    while let Some(next) = pending.pop() {
        let canonical = next.canonicalize()?;
        if seen.insert(canonical.clone()) {
            // A partition of an array has no slaves directory of its own.
            if canonical.join("partition").try_exists()?
                && let Some(whole) = canonical.parent()
            {
                pending.push(whole.to_owned());
            }
            let slaves = canonical.join("slaves");
            if slaves.try_exists()? {
                for slave in slaves.read_dir()? {
                    pending.push(slave?.path());
                }
            }
        }
    }
    Ok(seen)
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
        let id = 259 << 8;
        assert!(parse(&s, id).is_none(), "require a kernel device number");
        fs::write(s.join("dev"), "259:0\n").unwrap();
        assert!(parse(&s, id + 1).is_none(), "wrong node at advertised name");
        let d = parse(&s, id).unwrap();
        assert_eq!(d.path, Path::new("/dev/nvme0n1"));
        assert_eq!((d.size, d.sector_size), (1048576, 4096));
        fs::write(s.join("wwid"), "nvme-unique-id").unwrap();
        assert_ne!(parse(&s, id).unwrap(), d);
        fs::write(s.join("partition"), "1").unwrap();
        assert!(parse(&s, id).is_none());
        fs::remove_file(s.join("partition")).unwrap();
        let loopdev = temp.path().join("loop0");
        fs::rename(&s, &loopdev).unwrap();
        assert!(parse(&loopdev, id).is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn follows_partitioned_arrays_to_the_underlying_disks() -> std::io::Result<()> {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let source = root.join("sda");
        let unrelated = root.join("sdb");
        let partition = root.join("md0/md0p1");
        let slaves = root.join("md0/slaves");
        fs::create_dir_all(&partition)?;
        fs::write(partition.join("partition"), "1")?;
        fs::create_dir_all(&slaves)?;
        fs::create_dir_all(source.join("sda1"))?;
        fs::write(source.join("sda1/partition"), "1")?;
        fs::create_dir_all(source.join("sda2"))?;
        fs::write(source.join("sda2/partition"), "2")?;
        fs::create_dir(&unrelated)?;
        symlink(source.join("sda1"), slaves.join("sda1"))?;
        assert!(check_tree(&source, &partition).is_err());
        assert!(check_tree(&partition, &source).is_err());
        assert!(check_tree(&source.join("sda2"), &partition).is_err());
        assert!(check_tree(&source.join("sda2"), &source.join("sda1")).is_err());
        check_tree(&unrelated, &partition)?;
        Ok(())
    }
}
