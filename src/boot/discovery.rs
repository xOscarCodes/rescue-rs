//! Distinguish a boot record at a volume start from a surviving backup.
//! Only boot records with a plausible backward location need extra reads.
use super::{Cancel, Snapshot, View, Volume, invalid, le16, le32, le64, signed};
use std::io;

pub(crate) enum Placement {
    Primary,
    Backup(u64),
    Reject,
}

pub(crate) struct Probe<'a> {
    snapshot: &'a Snapshot,
    cancel: &'a Cancel,
    step: u64,
    left: usize,
}

impl<'a> Probe<'a> {
    pub(crate) fn new(snapshot: &'a Snapshot, cancel: &'a Cancel, step: u64) -> Self {
        // At most 128 checks per 4 MiB scan window. Each reads up to two
        // 64 KiB MFT records or four short FAT fields and one boot sector.
        Self {
            snapshot,
            cancel,
            step,
            left: 128,
        }
    }

    // The disk signature probe has already validated the sector size, total
    // length and fields needed to identify the FAT or NTFS family.
    pub(crate) fn locate(
        &mut self,
        b: &[u8],
        pos: u64,
        fs: &str,
        size: u64,
    ) -> io::Result<Placement> {
        use Placement::*;
        let (ss, hidden, copy) = match fs {
            "FAT32" => {
                let copy = le16(b, 50);
                if copy == 0 || copy == 0xffff {
                    return Ok(Primary);
                }
                (le16(b, 11), le32(b, 28), copy)
            }
            "exFAT" if (9..=12).contains(&b[108]) => (1u64 << b[108], le64(b, 64), 12),
            "NTFS" => (le16(b, 11), le32(b, 28), le64(b, 40)),
            _ => return Ok(Primary),
        };
        if !matches!(ss, 512 | 1024 | 2048 | 4096) {
            return Ok(Reject);
        }
        if pos == 0 || !signed(b) {
            return Ok(Primary);
        }
        if !pos.is_multiple_of(ss) || (fs == "FAT32" && copy >= le16(b, 14)) {
            return Ok(Reject);
        }
        let Some(delta) = copy.checked_mul(ss) else {
            return Ok(Reject);
        };
        let Some(base) = pos
            .checked_sub(delta)
            .filter(|base| base.is_multiple_of(self.step))
        else {
            return Ok(if hidden == 0 || hidden == pos / ss {
                Primary
            } else {
                Reject
            });
        };
        let blocks = size / ss;
        if hidden != 0 && hidden == pos / ss {
            return Ok(Primary);
        }

        let mut validate = |offset: u64, at: u64| -> io::Result<bool> {
            if size > self.snapshot.size - offset || at >= blocks {
                return Ok(false);
            }
            self.left = self
                .left
                .checked_sub(1)
                .ok_or_else(|| invalid("too many boot-copy probes in one scan window"))?;
            // Even a forged block address must stay inside this hypothesis.
            let disk = View::new(&self.snapshot.file, offset, size, self.cancel)?;
            let volume = Volume {
                disk,
                sector: ss,
                blocks,
                start: offset / ss,
            };
            match fs {
                "FAT32" => Ok(volume.fat32(b, at)?.is_some()),
                "NTFS" => volume.ntfs(b),
                "exFAT" => match b.get(..12 * ss as usize) {
                    Some(region) => volume.exfat(region),
                    None => Ok(false),
                },
                _ => Ok(false),
            }
        };

        if validate(base, copy)? {
            // A backup can outlive a reformat or encryption. Never present
            // its stale plaintext geometry over a different signed primary.
            let mut head = [0; 512];
            View::new(&self.snapshot.file, base, size, self.cancel)?.read_at(0, &mut head)?;
            if matches!(&head[3..11], b"-FVE-FS-" | b"ReFS    ")
                || signed(&head)
                    && crate::disk::filesystem(&head)
                        .is_some_and(|(other, len)| other != fs || len != size)
            {
                return Ok(Reject);
            }
            return Ok(Backup(base));
        }
        // A signed record with two feasible placements must be backed by
        // independent evidence before accepting either one. In particular,
        // never move a failed backup forward just because the disk has slack.
        if validate(pos, 0)? {
            Ok(Primary)
        } else {
            Ok(Reject)
        }
    }
}
