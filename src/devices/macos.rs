use super::Device;
use quick_xml::{Reader, events::Event};
use std::{collections::BTreeMap, io};

#[derive(Default)]
struct Plist(BTreeMap<String, Vec<String>>);

impl Plist {
    // Only retain scalar values of top-level keys and their array elements.
    // diskutil includes partition dictionaries before the whole-disk array.
    fn parse(bytes: &[u8]) -> io::Result<Self> {
        let malformed = |_| crate::invalid("invalid diskutil property list");
        let mut r = Reader::from_reader(bytes);
        let mut out = Self::default();
        let mut depth = 0usize;
        let mut key = None;
        loop {
            match r.read_event().map_err(malformed)? {
                Event::Start(e) if depth == 2 && e.name().as_ref() == "key" => {
                    let value = r
                        .read_text(e.name())
                        .map_err(malformed)?
                        .xml10_content()
                        .into_owned();
                    if out.0.insert(value.clone(), vec![]).is_some() {
                        return Err(crate::invalid("duplicate diskutil field"));
                    }
                    key = Some(value);
                }
                Event::Start(e)
                    if depth >= 2 && matches!(e.name().as_ref(), "string" | "integer") =>
                {
                    let value = r.read_text(e.name()).map_err(malformed)?;
                    if let Some(ref name) = key {
                        let decoded = quick_xml::escape::unescape(&value.xml10_content())
                            .map_err(|_| crate::invalid("invalid disk label"))?
                            .into_owned();
                        out.0.get_mut(name).unwrap().push(decoded);
                    }
                }
                Event::Empty(e) if depth == 2 && matches!(e.name().as_ref(), "true" | "false") => {
                    if let Some(ref name) = key {
                        out.0
                            .get_mut(name)
                            .unwrap()
                            .push((e.name().as_ref() == "true").to_string());
                    }
                }
                Event::Start(_) => depth += 1,
                Event::End(_) => {
                    depth = depth
                        .checked_sub(1)
                        .ok_or_else(|| crate::invalid("unexpected plist end"))?
                }
                Event::Eof if depth == 0 => return Ok(out),
                Event::Eof => return Err(crate::invalid("unfinished property list")),
                _ => {}
            }
        }
    }
    fn values(&self, name: &str) -> impl Iterator<Item = &str> {
        self.0.get(name).into_iter().flatten().map(String::as_str)
    }
    fn value(&self, name: &str) -> Option<&str> {
        self.values(name).next()
    }
    fn disks(&self) -> impl Iterator<Item = &str> {
        self.values("WholeDisks").filter(|name| {
            name.strip_prefix("disk")
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
        })
    }
    fn device(&self, name: &str) -> Option<Device> {
        if self.value("DeviceIdentifier")? != name
            || self.value("Whole") != Some("true")
            || self.value("VirtualOrPhysical") == Some("Virtual")
        {
            return None;
        }
        let identity = ["DeviceTreePath", "DiskUUID", "MediaUUID"]
            .map(|k| self.value(k).unwrap_or(""))
            .join("\0");
        Device::from_metadata(
            format!("/dev/{name}").into(),
            self.value("TotalSize")
                .or_else(|| self.value("Size"))?
                .parse()
                .ok()?,
            self.value("DeviceBlockSize")?.parse().ok()?,
            self.value("MediaName").unwrap_or(""),
            self.value("RemovableMedia").and_then(|s| s.parse().ok()),
            &identity,
        )
    }
    fn uses(&self, name: &str) -> bool {
        [
            "ParentWholeDisk",
            "DeviceIdentifier",
            "APFSPhysicalStores",
            "APFSPhysicalStore",
        ]
        .iter()
        .flat_map(|k| self.values(k))
        .any(|id| {
            let id = id.strip_prefix("/dev/").unwrap_or(id);
            id == name
                || id
                    .strip_prefix(name)
                    .and_then(|s| s.strip_prefix('s'))
                    .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit()))
        })
    }
}

#[cfg(target_os = "macos")]
fn info(path: &std::path::Path) -> io::Result<Plist> {
    let mut cmd = std::process::Command::new("/usr/sbin/diskutil");
    cmd.args(["info", "-plist"]).arg(path);
    Plist::parse(&super::query(cmd)?)
}

#[cfg(target_os = "macos")]
pub(super) fn enumerate(cancel: &crate::Cancel) -> io::Result<Vec<Device>> {
    let mut cmd = std::process::Command::new("/usr/sbin/diskutil");
    cmd.args(["list", "-plist", "physical"]);
    let listing = Plist::parse(&super::query(cmd)?)?;
    let mut items = vec![];
    for name in listing.disks() {
        cancel.check()?;
        if let Ok(meta) = info(&std::path::Path::new("/dev").join(name))
            && let Some(disk) = meta.device(name)
        {
            items.push(disk);
        }
    }
    Ok(items)
}

#[cfg(target_os = "macos")]
pub(super) fn check_destination(disk: &Device, parent: &std::path::Path) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let mut mount = parent;
    let volume = mount.metadata()?.dev();
    while let Some(next) = mount.parent() {
        if next.metadata()?.dev() != volume {
            break;
        }
        mount = next;
    }
    if info(mount)?.uses(disk.path.file_name().unwrap().to_str().unwrap()) {
        return Err(crate::invalid("destination uses the selected disk"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn physical_whole_disks_plist() {
        let list=Plist::parse(br#"<?xml version="1.0"?><plist version="1.0"><dict><key>AllDisksAndPartitions</key><array><dict><key>DeviceIdentifier</key><string>disk1s1</string></dict></array><key>WholeDisks</key><array><string>disk1</string><string>disk10</string><string>disk1s3</string><string>disk../../</string></array></dict></plist>"#).unwrap();
        assert_eq!(list.disks().collect::<Vec<_>>(), ["disk1", "disk10"]);
        let info=Plist::parse(br#"<plist><dict><key>DeviceIdentifier</key><string>disk1</string><key>Whole</key><true/><key>TotalSize</key><integer>4294967296</integer><key>DeviceBlockSize</key><integer>4096</integer><key>MediaName</key><string>Q &amp; A</string><key>RemovableMedia</key><false/></dict></plist>"#).unwrap();
        assert!(info.device("disk2").is_none());
        let d = info.device("disk1").unwrap();
        assert_eq!(d.size, 1 << 32);
        assert_eq!(d.model, "Q & A");
        assert_eq!(d.removable, Some(false));
        let apfs=Plist::parse(br#"<plist><dict><key>APFSPhysicalStores</key><array><dict><key>DeviceIdentifier</key><string>disk10s2</string></dict></array></dict></plist>"#).unwrap();
        assert!(apfs.uses("disk10"));
        assert!(!apfs.uses("disk1"));
        assert!(Plist::parse(b"<plist><dict>").is_err());
    }
}
