//! Read-only disk discovery. Listing queries operating system metadata. It
//! never scans a device for contents or requests additional privileges.
use crate::{Cancel, invalid};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    io,
    path::{Path, PathBuf},
};

#[cfg(any(target_os = "linux", test))]
mod linux;
#[cfg(any(target_os = "macos", test))]
mod macos;
#[cfg(any(windows, test))]
mod windows;

#[cfg(target_os = "linux")]
use linux as host;
#[cfg(target_os = "linux")]
pub(crate) use linux::check_block_destination;
#[cfg(target_os = "macos")]
use macos as host;
#[cfg(windows)]
use windows as host;

/// An OS-reported whole device, captured at enumeration time. The private
/// identity includes locally available media identifiers. It is a change
/// detector, not a proof that media have remained untouched.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Device {
    pub path: PathBuf,
    pub size: u64,
    pub sector_size: u32,
    pub model: String,
    pub removable: Option<bool>,
    #[serde(skip)]
    pub(crate) identity: String,
    #[serde(skip)]
    pub(crate) mounts: Vec<PathBuf>,
}

impl Device {
    fn from_metadata(
        path: PathBuf,
        size: u64,
        sector_size: u32,
        model: &str,
        removable: Option<bool>,
        evidence: &str,
    ) -> Option<Self> {
        if size == 0
            || size > i64::MAX as u64
            || !sector_size.is_power_of_two()
            || !(512..=65536).contains(&sector_size)
            || !size.is_multiple_of(sector_size as u64)
        {
            return None;
        }
        let model: String = model
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(160)
            .collect();
        let mut hash = Sha256::new();
        for part in [path.to_str()?, &model, evidence] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part.as_bytes());
        }
        Some(Self {
            path,
            size,
            sector_size,
            model,
            removable,
            identity: format!("{:x}", hash.finalize()),
            mounts: vec![],
        })
    }

    /// Select one advertised path by exact spelling. No aliases, paths to
    /// partitions, arbitrary character devices or device namespace escapes.
    pub fn select(path: &Path, cancel: &Cancel) -> io::Result<Self> {
        list(cancel)?
            .into_iter()
            .find(|d| d.path.as_os_str() == path.as_os_str())
            .ok_or_else(|| invalid("device is not in the current disk list"))
    }

    pub(crate) fn recheck(&self, cancel: &Cancel) -> io::Result<()> {
        let selected = Self::select(&self.path, cancel)?;
        if selected != *self {
            return Err(invalid("disk identity, geometry or mounts changed"));
        }
        Ok(())
    }

    #[cfg(not(target_os = "linux"))]
    pub(crate) fn check_destination(&self, container: &Path) -> io::Result<()> {
        #[cfg(any(windows, target_os = "macos"))]
        {
            host::check_destination(self, &container.canonicalize()?)
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = container;
            Err(io::ErrorKind::Unsupported.into())
        }
    }
}

/// List nonempty whole disks with a known, supported logical sector size.
/// Device paths and model strings are untrusted data.
pub fn list(cancel: &Cancel) -> io::Result<Vec<Device>> {
    cancel.check()?;
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        let mut items = host::enumerate(cancel)?;
        items.sort_by(|a, b| a.path.cmp(&b.path));
        if items.windows(2).any(|w| w[0].path == w[1].path) {
            return Err(invalid("ambiguous disk identity"));
        }
        cancel.check()?;
        Ok(items)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(any(windows, target_os = "macos"))]
fn query(mut command: std::process::Command) -> io::Result<Vec<u8>> {
    use std::process::Stdio;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = command.spawn()?;
    let result = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing disk metadata stream"))
        .and_then(|pipe| read_metadata(pipe, 16 << 20));
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let bytes = result?;
    if !status.success() {
        return Err(io::Error::other(
            "the operating system could not supply disk metadata",
        ));
    }
    Ok(bytes)
}

#[cfg(any(windows, target_os = "macos", test))]
fn read_metadata(input: impl io::Read, limit: u64) -> io::Result<Vec<u8>> {
    use io::Read;
    let mut bytes = Vec::new();
    input.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(invalid("disk metadata exceeds the size limit"));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_reads_are_bounded_before_parsing() {
        assert_eq!(read_metadata(&b"1234"[..], 4).unwrap(), b"1234");
        let mut input = io::Cursor::new(b"too much data");
        assert!(read_metadata(&mut input, 4).is_err());
        assert_eq!(input.position(), 5);
    }

    #[test]
    fn geometry_and_identity() {
        let dev = |size, sector, id| {
            Device::from_metadata("/dev/sda".into(), size, sector, "  Disk\n", Some(true), id)
        };
        for (size, sector) in [
            (0, 512),
            (1, 512),
            (8192, 0),
            (8192, 5120),
            (4095, 4096),
            (u64::MAX, 512),
        ] {
            assert!(dev(size, sector, "id").is_none());
        }
        let one = dev(4096, 512, "secret-id").unwrap();
        assert_eq!(one.model, "Disk");
        assert_ne!(one, dev(4096, 512, "other-id").unwrap());
        let serialized = serde_json::to_string(&one).unwrap();
        assert!(!serialized.contains("secret-id") && !serialized.contains("identity"));
        let cancel = Cancel::default();
        cancel.cancel();
        assert_eq!(
            list(&cancel).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
    }
}
