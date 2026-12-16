//! Conservative FAT12/16/32 root directory undelete.
//!
//! Deleting a FAT file normally erases its cluster chain. Accept the contiguous
//! guess only when the complete range is free in every active FAT. A free
//! range does not establish that its bytes have survived, or rule out fragments.
use crate::{Cancel, View, invalid, source::Snapshot};
use serde::Serialize;
use std::{collections::BTreeSet, io, path::Path};

#[derive(Serialize, Clone, Debug)]
pub struct Deleted {
    /// Absolute byte address of the short directory entry.
    pub entry: u64,
    /// Lossy 8.3 hint only. Never used as a destination path.
    pub name: String,
    pub offset: u64,
    pub size: u64,
    pub contiguous_free: bool,
}

fn n16(b: &[u8]) -> u64 {
    u16::from_le_bytes(b[..2].try_into().unwrap()) as u64
}
fn n32(b: &[u8]) -> u64 {
    u32::from_le_bytes(b[..4].try_into().unwrap()) as u64
}
struct Volume<'a> {
    image: View<'a>,
    base: u64,
    bits: u8,
    cluster_size: u64,
    count: u64,
    fat: u64,
    copies: u64,
    fat_bytes: u64,
    root: u64,
    root_bytes: u64,
    data: u64,
}
impl<'a> Volume<'a> {
    fn new(s: &'a Snapshot, base: u64, cancel: &'a Cancel) -> io::Result<Self> {
        let image = View::new(
            &s.file,
            base,
            s.size
                .checked_sub(base)
                .ok_or_else(|| invalid("partition starts outside image"))?,
            cancel,
        )?;
        let mut b = [0; 512];
        image.read_at(0, &mut b)?;
        let sector = n16(&b[11..]);
        let unit = b[13] as u64;
        let reserved = n16(&b[14..]);
        let mut copies = b[16] as u64;
        let root_bytes = n16(&b[17..]) * 32;
        if b[510..] != [85, 170]
            || !matches!(sector, 512 | 1024 | 2048 | 4096)
            || !unit.is_power_of_two()
            || reserved == 0
            || !matches!(copies, 1 | 2)
            || b[21] < 0xf0
        {
            return Err(invalid("invalid FAT boot sector"));
        }
        let mut sectors = n16(&b[19..]);
        if sectors == 0 {
            sectors = n32(&b[32..])
        }
        let fat16 = n16(&b[22..]);
        let fat_bytes = sector * if fat16 == 0 { n32(&b[36..]) } else { fat16 };
        let mut fat = reserved * sector;
        let root_at = fat + copies * fat_bytes;
        let data = root_at + root_bytes.div_ceil(sector) * sector;
        let cluster_size = unit * sector;
        if data >= sectors * sector || sectors * sector > image.len() {
            return Err(invalid("FAT volume outside image"));
        }
        let count = (sectors * sector - data) / cluster_size;
        let bits = if count < 4085 {
            12
        } else if count < 65525 {
            16
        } else {
            32
        };
        if count == 0
            || count > 0x0ffffff5
            || ((count + 2) * bits as u64).div_ceil(8) > fat_bytes
            || (bits == 32) != (fat16 == 0)
            || (bits == 32) != (root_bytes == 0)
        {
            return Err(invalid("inconsistent FAT geometry"));
        }
        let root = if bits == 32 {
            let flags = n16(&b[40..]);
            if flags & 128 != 0 {
                let active = flags & 15;
                if active >= copies {
                    return Err(invalid("invalid active FAT"));
                }
                fat += active * fat_bytes;
                copies = 1;
            }
            n32(&b[44..])
        } else {
            root_at
        };
        Ok(Self {
            image,
            base,
            bits,
            cluster_size,
            count,
            fat,
            copies,
            fat_bytes,
            root,
            root_bytes,
            data,
        })
    }
    fn byte(&self, cluster: u64) -> io::Result<u64> {
        if !(2..self.count + 2).contains(&cluster) {
            return Err(invalid("invalid FAT cluster"));
        }
        Ok(self.data + (cluster - 2) * self.cluster_size)
    }
    fn link(&self, cluster: u64, copy: u64) -> io::Result<u64> {
        let mut bytes = [0; 4];
        let n = if self.bits == 32 { 4 } else { 2 };
        self.image.read_at(
            self.fat + copy * self.fat_bytes + cluster * self.bits as u64 / 8,
            &mut bytes[..n],
        )?;
        Ok(match self.bits {
            12 if cluster & 1 == 1 => n16(&bytes) >> 4,
            12 => n16(&bytes) & 0xfff,
            16 => n16(&bytes),
            _ => n32(&bytes) & 0x0fff_ffff,
        })
    }
    fn root_entries(&self, mut visit: impl FnMut(Deleted) -> io::Result<bool>) -> io::Result<()> {
        let mut next = self.root;
        let mut visited = BTreeSet::new();
        let mut scanned = 0u64;
        let mut cluster_reads = 0u64;
        loop {
            let (offset, size) = if self.bits == 32 {
                if !visited.insert(next) {
                    return Err(invalid("cyclic FAT root directory chain"));
                }
                (self.byte(next)?, self.cluster_size)
            } else {
                (self.root, self.root_bytes)
            };
            scanned += size;
            if scanned > 32 << 20 {
                return Err(invalid("FAT root directory exceeds scan limit"));
            }
            let mut dir = vec![0; size as usize];
            self.image.read_at(offset, &mut dir)?;
            for (i, e) in dir.as_chunks::<32>().0.iter().enumerate() {
                if e[0] == 0 {
                    return Ok(());
                }
                if e[0] != 229 || e[11] & 0xd8 != 0 {
                    continue;
                }
                let size = n32(&e[28..]);
                let mut cluster = n16(&e[26..]);
                if self.bits == 32 {
                    cluster |= (n16(&e[20..]) & 0xfff) << 16
                }
                let Ok(start) = self.byte(cluster) else {
                    continue;
                };
                let n = size.div_ceil(self.cluster_size);
                if size == 0 || cluster + n > self.count + 2 {
                    continue;
                }
                let mut free = true;
                'fat: for copy in 0..self.copies {
                    for c in cluster..cluster + n {
                        cluster_reads += 1;
                        if cluster_reads > 8_000_000 {
                            return Err(invalid("FAT allocation-check limit exceeded"));
                        }
                        if self.link(c, copy)? != 0 {
                            free = false;
                            break 'fat;
                        }
                    }
                }
                let hint = |field: &[u8]| -> String {
                    field
                        .trim_ascii_end()
                        .iter()
                        .map(|b| {
                            if b.is_ascii_alphanumeric() || *b == b'-' {
                                *b as char
                            } else {
                                '_'
                            }
                        })
                        .collect()
                };
                let mut name = format!("_{}", hint(&e[1..8]));
                let ext = hint(&e[8..11]);
                if !ext.is_empty() {
                    name.push('.');
                    name.push_str(&ext)
                }
                if !visit(Deleted {
                    entry: self.base + offset + i as u64 * 32,
                    name,
                    offset: self.base + start,
                    size,
                    contiguous_free: free,
                })? {
                    return Ok(());
                }
            }
            if self.bits != 32 {
                return Ok(());
            }
            next = self.link(next, 0)?;
            if next >= 0x0ffffff8 {
                return Ok(());
            }
        }
    }
}
/// Visit deleted short file entries in the root of a FAT volume.
pub fn deleted(
    image: &Path,
    base: u64,
    cancel: &Cancel,
    mut visit: impl FnMut(Deleted),
) -> io::Result<()> {
    let s = Snapshot::open(image)?;
    Volume::new(&s, base, cancel)?.root_entries(|item| {
        visit(item);
        Ok(true)
    })?;
    s.check()
}
/// Export an unallocated contiguous candidate by its directory entry address.
/// Returns SHA-256 of the exported data. Original fragmentation is unknown.
pub fn undelete(
    image: &Path,
    base: u64,
    entry: u64,
    dst: &Path,
    cancel: &Cancel,
) -> io::Result<String> {
    let s = Snapshot::open(image)?;
    let v = Volume::new(&s, base, cancel)?;
    let mut selected = None;
    v.root_entries(|item| {
        if item.entry == entry {
            selected = Some(item);
            Ok(false)
        } else {
            Ok(true)
        }
    })?;
    let item = selected.ok_or_else(|| invalid("deleted entry not found"))?;
    if !item.contiguous_free {
        return Err(invalid("clusters have been reallocated"));
    }
    crate::disk::export_snapshot(&s, dst, item.offset, item.size, cancel)
}
