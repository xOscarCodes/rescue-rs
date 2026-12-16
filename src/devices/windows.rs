use super::Device;
use serde::Deserialize;
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
struct Disk {
    number: u32,
    model: String,
    bytes: u64,
    sector: u32,
    identity: String,
    mounts: Vec<PathBuf>,
}
fn parse(bytes: &[u8]) -> io::Result<Vec<Device>> {
    let entries: Vec<Disk> =
        serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes))?;
    let mut devices = vec![];
    for entry in entries {
        if let Some(mut disk) = Device::from_metadata(
            format!(r"\\.\PhysicalDrive{}", entry.number).into(),
            entry.bytes,
            entry.sector,
            &entry.model,
            None,
            &entry.identity,
        ) {
            disk.mounts = entry.mounts;
            disk.mounts.sort();
            devices.push(disk);
        }
    }
    Ok(devices)
}

#[cfg(windows)]
pub(super) fn enumerate(cancel: &crate::Cancel) -> io::Result<Vec<Device>> {
    // The command is constant. No client value, filename or disk-supplied
    // string is interpolated into script text. Use the OS storage provider.
    const QUERY: &str = r#"
$ErrorActionPreference='Stop'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$ns='root/Microsoft/Windows/Storage'
$parts=@(Get-CimInstance -Namespace $ns -ClassName MSFT_Partition)
$list=@(foreach ($d in (Get-CimInstance -Namespace $ns -ClassName MSFT_Disk)) {
    $paths=@(foreach ($p in $parts) {
        if ($p.DiskNumber -eq $d.Number) {
            foreach ($path in $p.AccessPaths) { if ($path) { [string]$path } }
        }
    })
    [PSCustomObject]@{number=[uint32]$d.Number; model=[string]$d.FriendlyName;
        bytes=[uint64]$d.Size; sector=[uint32]$d.LogicalSectorSize;
        identity=([string]$d.UniqueId + '|' + [string]$d.SerialNumber + '|' + [string]$d.Path);
        mounts=$paths}
})
ConvertTo-Json -InputObject $list -Compress -Depth 4
"#;
    let root =
        std::env::var_os("SystemRoot").ok_or_else(|| crate::invalid("cannot locate Windows"))?;
    let mut command = std::process::Command::new(
        Path::new(&root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
    );
    command.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        QUERY,
    ]);
    cancel.check()?;
    parse(&super::query(command)?)
}

fn drive_path(path: &Path) -> String {
    let s = path.to_string_lossy().replace('/', r"\").to_lowercase();
    let plain = s.strip_prefix(r"\\?\").unwrap_or(&s);
    format!(r"{}\", plain.trim_end_matches('\\'))
}
pub(super) fn check_destination(disk: &Device, parent: &Path) -> io::Result<()> {
    let path = drive_path(parent);
    if disk
        .mounts
        .iter()
        .any(|mount| path.starts_with(&drive_path(mount)))
    {
        return Err(crate::invalid(
            "destination uses a volume on the selected disk",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn storage_query_identifies_whole_disks_and_refuses_mounted_partitions() {
        let list=br#"[{"number":12,"model":"NVMe","bytes":1099511627776,"sector":4096,"identity":"id","mounts":["E:\\","D:\\mnt\\work\\"]}]"#;
        let d = &parse(list).unwrap()[0];
        assert_eq!(d.path, Path::new(r"\\.\PhysicalDrive12"));
        assert_eq!((d.size, d.sector_size), (1 << 40, 4096));
        for p in [
            r"\\?\E:\",
            r"e:\case",
            r"D:\MNT\work",
            r"\\?\d:\mnt\work\sub",
        ] {
            assert!(check_destination(d, Path::new(p)).is_err(), "{p}");
        }
        assert!(check_destination(d, Path::new(r"D:\mnt\work2")).is_ok());
        assert!(parse(b"[]").unwrap().is_empty());
        assert!(parse(br#"[{"number":"../../x"}]"#).is_err());
    }
}
