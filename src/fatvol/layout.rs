//! Decode the boot parameter block and bound all regions by the declared volume.
use super::{Run, invalid, io, u16_at, u32_at, u64_at};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Format {
    Fat12,
    Fat16,
    Fat32,
    Exfat,
}

pub(super) struct Layout {
    pub kind: Format,
    pub unit: u64,
    pub count: u64,
    pub fat: u64,
    pub fat_bytes: u64,
    pub mirrored: bool,
    pub active: u8,
    pub root: u64,
    pub fixed: Option<Run>,
    pub heap: u64,
}

impl Layout {
    pub fn parse(b: &[u8; 512], bytes: u64) -> io::Result<Self> {
        if b[510..] != [0x55, 0xaa] {
            return Err(invalid("missing FAT boot signature"));
        }
        if &b[3..11] == b"EXFAT   " {
            return Self::exfat(b, bytes);
        }
        let sector = u16_at(b, 11);
        let spc = u64::from(b[13]);
        let reserved = u16_at(b, 14);
        let copies = u64::from(b[16]);
        let root_bytes = 32 * u16_at(b, 17);
        let total = match u16_at(b, 19) {
            0 => u32_at(b, 32),
            n => n,
        };
        let fat16 = u16_at(b, 22);
        if !matches!(sector, 512 | 1024 | 2048 | 4096)
            || !spc.is_power_of_two()
            || reserved == 0
            || !matches!(copies, 1 | 2)
            || b[21] < 0xf0
            || (fat16 == 0) != (root_bytes == 0)
        {
            return Err(invalid("invalid FAT boot parameters"));
        }
        let fat_bytes = sector * if fat16 == 0 { u32_at(b, 36) } else { fat16 };
        let root_at = reserved * sector + copies * fat_bytes;
        let heap = root_at + root_bytes.div_ceil(sector) * sector;
        let unit = sector * spc;
        if total * sector > bytes || heap >= total * sector {
            return Err(invalid("FAT volume exceeds image or has no data region"));
        }
        let count = (total * sector - heap) / unit;
        // Explicit FAT32 BPBs also occur on small forced-format volumes.
        let (kind, bits) = if fat16 == 0 {
            (Format::Fat32, 32)
        } else if count < 4085 {
            (Format::Fat12, 12)
        } else {
            (Format::Fat16, 16)
        };
        if count == 0
            || count > 0x0fff_fff5
            || (kind == Format::Fat16 && count >= 65525)
            || ((count + 2) * bits).div_ceil(8) > fat_bytes
        {
            return Err(invalid("inconsistent FAT cluster count"));
        }
        let flags = if kind == Format::Fat32 { b[40] } else { 0 };
        let active = if flags & 0x80 != 0 { flags & 0x0f } else { 0 };
        if u64::from(active) >= copies {
            return Err(invalid("active FAT outside volume"));
        }
        Ok(Self {
            kind,
            unit,
            count,
            fat: reserved * sector + u64::from(active) * fat_bytes,
            fat_bytes,
            mirrored: copies == 2 && flags & 0x80 == 0,
            active,
            root: u32_at(b, 44) & 0x0fff_ffff,
            fixed: (root_bytes > 0).then_some(Run {
                at: root_at,
                len: root_bytes,
            }),
            heap,
        })
    }

    fn exfat(b: &[u8], bytes: u64) -> io::Result<Self> {
        let copies = b[110];
        let active = b[106] & 1;
        let shift = u16::from(b[108]) + u16::from(b[109]);
        if !(9..=12).contains(&b[108])
            || shift > 25
            || !matches!(copies, 1 | 2)
            || active >= copies
            || b[11..64].iter().any(|&n| n != 0)
        {
            return Err(invalid("invalid exFAT boot parameters"));
        }
        let sector = 1u64 << b[108];
        let unit = 1u64 << shift;
        let sectors = u64_at(b, 72);
        let fat = u32_at(b, 80) * sector;
        let fat_bytes = u32_at(b, 84) * sector;
        let heap = u32_at(b, 88) * sector;
        let count = u32_at(b, 92);
        if sectors > bytes / sector
            || !(1..=0xffff_fff5).contains(&count)
            || fat < 24 * sector
            || fat_bytes < (count + 2) * 4
            || fat + u64::from(copies) * fat_bytes > heap
            || heap + count * unit > sectors * sector
        {
            return Err(invalid("inconsistent exFAT heap or FAT geometry"));
        }
        Ok(Self {
            kind: Format::Exfat,
            unit,
            count,
            fat: fat + u64::from(active) * fat_bytes,
            fat_bytes,
            mirrored: false,
            active,
            root: u32_at(b, 96),
            fixed: None,
            heap,
        })
    }

    pub fn is_cluster(&self, cluster: u64) -> bool {
        let reserved = match self.kind {
            Format::Fat12 => 0xff0,
            Format::Fat16 => 0xfff0,
            Format::Fat32 => 0x0fff_fff0,
            Format::Exfat => 0xffff_fff7,
        };
        (2..self.count + 2).contains(&cluster) && cluster < reserved
    }

    pub fn end_of_chain(&self, link: u64) -> bool {
        link >= match self.kind {
            Format::Fat12 => 0xff8,
            Format::Fat16 => 0xfff8,
            Format::Fat32 => 0x0fff_fff8,
            Format::Exfat => 0xffff_ffff,
        }
    }

    /// Only called with validated cluster numbers.
    pub fn offset(&self, cluster: u64) -> u64 {
        self.heap + (cluster - 2) * self.unit
    }
}
