//! Revalidate an explicit offset from a deep scan before and after copying.
//! Reread only bounded records. Never infer a replacement boot sector here.
use super::*;
use std::collections::BTreeMap;

#[derive(PartialEq, Eq)]
pub(super) struct Evidence {
    at: u64,
    pub label: &'static str,
    pub bytes: u64,
    digest: [u8; 32],
}

pub(super) type Records = BTreeMap<u64, Evidence>;

pub(super) fn validate(
    source: &Snapshot,
    offsets: &[u64],
    ss: u64,
    cancel: &Cancel,
) -> io::Result<Records> {
    let view = View::new(&source.file, 0, source.size, cancel)?;
    let mut result = Records::new();
    let mut buf = [0; 12 * 4096];
    for &at in offsets {
        let left = source
            .size
            .checked_sub(at)
            .filter(|n| *n >= 512 && at.is_multiple_of(512))
            .ok_or_else(|| invalid("invalid backup record location"))?;
        let len = left.min(buf.len() as u64) as usize;
        let b = &mut buf[..len];
        view.read_at(at, b)?;
        let (base, label, bytes, span) =
            if let Some((label @ ("FAT32" | "exFAT" | "NTFS"), bytes)) = filesystem(b) {
                let sector = if label == "exFAT" {
                    1u64 << b[108]
                } else {
                    u64::from(le16(b, 11))
                };
                if sector != ss {
                    return Err(invalid("backup sector size differs from the disk"));
                }
                let Placement::Backup(base) =
                    Probe::new(source, cancel, ss).locate(b, at, label, bytes)?
                else {
                    return Err(invalid("boot record does not validate as a backup"));
                };
                let (donor, replacement, _) =
                    crate::boot::checked_backup(source, base, bytes, ss as u32, cancel)?;
                if at != donor {
                    return Err(invalid(
                        "backup selection differs from the validated boot donor",
                    ));
                }
                (base, label, bytes, replacement.len() as u64)
            } else if let Some((base, sb)) = crate::ext::backup_superblock(b, at, source.size) {
                let mut head = [0; 2048];
                let volume = View::new(&source.file, base, sb.volume_size, cancel)?;
                volume.read_at(0, &mut head)?;
                let mut next = [0; 8];
                volume.read_at(ss, &mut next)?;
                let uuid = &head[1128..1144];
                if (le16(&head, 1080) == 0xef53
                    && uuid.iter().any(|&v| v != 0)
                    && uuid != &b[104..120])
                    || matches!(&head[3..11], b"-FVE-FS-" | b"ReFS    ")
                    || &head[512..520] == b"EFI PART"
                    || &next == b"EFI PART"
                {
                    return Err(invalid(
                        "backup conflicts with the primary identity or partition table",
                    ));
                }
                let label = match sb.filesystem.as_str() {
                    "ext2" => "ext2",
                    "ext3" => "ext3",
                    "ext4" => "ext4",
                    _ => return Err(invalid("unsupported backup filesystem")),
                };
                (base, label, sb.volume_size, 1024)
            } else {
                return Err(invalid(format!("no supported backup record at byte {at}")));
            };
        if !base.is_multiple_of(ss)
            || base >= at
            || bytes > source.size - base
            || span > left
            || span > bytes
            || at - base > bytes - span
        {
            return Err(invalid("backup record lies outside the measured volume"));
        }
        let evidence = Evidence {
            at,
            label,
            bytes,
            digest: Sha256::digest(&b[..span as usize]).into(),
        };
        if result.insert(base, evidence).is_some() {
            return Err(invalid("supply only one backup per volume"));
        }
    }
    Ok(result)
}
