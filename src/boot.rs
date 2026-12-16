//! Restore boot records, repair mirrored FATs or initialize an erased FAT12/16
//! root on a new whole-image copy. See docs/boot.md, docs/fat-rebuild.md and
//! docs/fat-root.md for evidence requirements and limits.
mod companions;
pub(crate) mod discovery;
mod fat;
pub(crate) use fat::{check_fat_in, init_fat_root_in, rebuild_fat_in, repair_fat_in};
pub use fat::{compare_fat, compare_fat_report, init_fat_root, rebuild_fat, repair_fat};

use crate::{Cancel, View, invalid, source::Snapshot};
use std::{
    io::{self, Seek, SeekFrom, Write},
    path::Path,
};

// Every boot sector is at least 512 bytes. Record sizes are checked before use.
fn le16(b: &[u8], i: usize) -> u64 {
    u16::from_le_bytes(b[i..i + 2].try_into().unwrap()) as u64
}
fn le32(b: &[u8], i: usize) -> u64 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as u64
}
fn le64(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    Fat32,
    Ntfs,
    Exfat,
}

/// An explicit script direction constrains the independently validated choice.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Donor {
    Original,
    Backup,
}

struct BootRecord {
    kind: Kind,
    // Volume-relative sector numbers.
    at: u64,
    other: u64,
    bytes: Vec<u8>,
}

struct Volume<'a> {
    disk: View<'a>,
    sector: u64,
    blocks: u64,
    start: u64,
}

fn signed(b: &[u8]) -> bool {
    (b[0] == 0xe9 || (b[0] == 0xeb && b[2] == 0x90)) && b[510..512] == [0x55, 0xaa]
}

impl Volume<'_> {
    // A standalone partition image can retain its original offset. For an
    // embedded partition require a nonzero stored offset to agree with base.
    fn matches_offset(&self, offset: u64) -> bool {
        self.start == 0 || offset == 0 || offset == self.start
    }

    // Check the reserved FAT entries and first root link against independent
    // allocation data. A plausible boot sector from an old format is insufficient.
    fn fat_head(
        &self,
        at: u64,
        root: u64,
        count: u64,
        media: Option<u8>,
    ) -> io::Result<Option<u64>> {
        let mut hdr = [0; 8];
        let mut entry = [0; 4];
        self.disk.read_at(at * self.sector, &mut hdr)?;
        self.disk.read_at(at * self.sector + 4 * root, &mut entry)?;
        let next = if let Some(media) = media {
            // FAT32 reserves the high nibble. Entry 1 also contains status bits.
            if le32(&hdr, 0) & 0x0fff_ffff != (0x0fff_ff00 | u64::from(media))
                || le32(&hdr, 4) & 0x03ff_ffff != 0x03ff_ffff
            {
                return Ok(None);
            }
            let next = le32(&entry, 0) & 0x0fff_ffff;
            if (0x0fff_fff0..0x0fff_fff8).contains(&next) {
                return Ok(None);
            }
            next
        } else {
            if le32(&hdr, 0) != 0xffff_fff8 || le32(&hdr, 4) != 0xffff_ffff {
                return Ok(None);
            }
            le32(&entry, 0)
        };
        let eoc = if media.is_some() {
            0x0fff_fff8
        } else {
            0xffff_ffff
        };
        Ok((next >= eoc || (next != root && (2..count + 2).contains(&next))).then_some(next))
    }

    // Return the sector of the opposite copy on success. Each backup must
    // identify its own position, even if the primary header was completely lost.
    fn fat32(&self, b: &[u8], at: u64) -> io::Result<Option<u64>> {
        let spc = u64::from(b[13]);
        let reserved = le16(b, 14);
        let copies = u64::from(b[16]);
        // mkfs.fat can use the 16-bit sector count for forced small FAT32.
        // Exactly one total may be set, and it must cover this volume.
        let total = match (le16(b, 19), le32(b, 32)) {
            (0, full) => full,
            (short, 0) => short,
            _ => return Ok(None),
        };
        let size = le32(b, 36);
        let flags = le16(b, 40);
        let root = le32(b, 44);
        let info = le16(b, 48);
        let backup = le16(b, 50);
        let heap = reserved + copies * size;
        if !signed(b)
            || matches!(&b[3..11], b"-FVE-FS-" | b"ReFS    " | b"NTFS    ")
            || le16(b, 11) != self.sector
            || !spc.is_power_of_two()
            || !matches!(copies, 1 | 2)
            || le16(b, 17) != 0
            || !matches!(b[21], 0xf0 | 0xf8..=0xff)
            || le16(b, 22) != 0
            || !self.matches_offset(le32(b, 28))
            || total != self.blocks
            || heap >= self.blocks
            || flags & !0x8f != 0
            || le16(b, 42) != 0
            || (info != 0xffff && info >= reserved)
            || !(1..reserved).contains(&backup)
            || backup == info
            || (at != 0 && at != backup)
        {
            return Ok(None);
        }
        let count = (self.blocks - heap) / spc;
        if count > 0x0fff_fff5
            || (count + 2) * 4 > self.sector * size
            || !(2..count + 2).contains(&root)
            || root >= 0x0fff_fff0
        {
            return Ok(None);
        }
        let active = flags & 15;
        if flags & 0x80 != 0 && active >= copies {
            return Ok(None);
        }
        let mut first = None;
        for index in 0..copies {
            if flags & 0x80 != 0 && index != active {
                continue;
            }
            let link = self.fat_head(reserved + index * size, root, count, Some(b[21]))?;
            if link.is_none() || (first.is_some() && first != link) {
                return Ok(None);
            }
            first = link;
        }
        Ok(Some(if at == 0 { backup } else { 0 }))
    }

    fn exfat(&self, b: &[u8]) -> io::Result<bool> {
        let ss = self.sector as usize;
        let fat = le32(b, 80);
        let size = le32(b, 84);
        let heap = le32(b, 88);
        let count = le32(b, 92);
        let root = le32(b, 96);
        let offset = le64(b, 64);
        // TexFAT needs a trustworthy live active-FAT bit. The backup's
        // unchecked flags cannot establish which transaction was committed.
        if &b[..11] != b"\xeb\x76\x90EXFAT   "
            || b[11..64] != [0; 53]
            || !self.matches_offset(offset)
            || le64(b, 72) != self.blocks
            || fat < 24
            || fat + size > heap
            || heap >= self.blocks
            || size * self.sector < 4 * (count + 2)
            || !(1..=0xffff_fff5).contains(&count)
            || !(2..count + 2).contains(&root)
            || le16(b, 104) != 0x100
            || le16(b, 106) & !0x0e != 0
            || u32::from(b[108]) != self.sector.trailing_zeros()
            || b[109] > 25 - b[108]
            || b[110] != 1
            || !matches!(b[112], 0..=100 | 255)
            || b[113..120] != [0; 7]
            || le16(b, 510) != 0xaa55
            || count != ((self.blocks - heap) >> b[109]).min(0xffff_fff5)
            || b[10 * ss..11 * ss].iter().any(|&x| x != 0)
            || (2..=9).any(|end| le32(b, end * ss - 4) != 0xaa55_0000)
        {
            return Ok(false);
        }
        let mut sum = 0u32;
        for (i, &byte) in b[..11 * ss].iter().enumerate() {
            // VolumeFlags and PercentInUse are allowed to change independently.
            if !matches!(i, 106 | 107 | 112) {
                sum = sum.rotate_right(1).wrapping_add(u32::from(byte));
            }
        }
        if !b[11 * ss..]
            .as_chunks::<4>()
            .0
            .iter()
            .all(|word| *word == sum.to_le_bytes())
        {
            return Ok(false);
        }
        Ok(self.fat_head(fat, root, count, None)?.is_some())
    }

    fn ntfs(&self, b: &[u8]) -> io::Result<bool> {
        let sectors = self.blocks - 1; // Last sector is outside the cluster array.
        let mft = le64(b, 48);
        let mirror = le64(b, 56);
        if !signed(b)
            || &b[3..11] != b"NTFS    "
            || le16(b, 11) != self.sector
            || b[14..21] != [0; 7]
            || b[21] != 0xf8
            || le16(b, 22) != 0
            || !self.matches_offset(le32(b, 28))
            || le32(b, 32) != 0
            || le64(b, 40) != sectors
            || b[65..68] != [0; 3]
            || b[69..72] != [0; 3]
        {
            return Ok(false);
        }
        let checksum = le32(b, 80) as u32;
        if checksum != 0
            && checksum
                != (0..80)
                    .step_by(4)
                    .fold(0u32, |sum, i| sum.wrapping_add(le32(b, i) as u32))
        {
            return Ok(false);
        }
        let spc = match b[13] {
            n if n.is_power_of_two() => u64::from(n),
            244..=255 => 1 << (256 - u32::from(b[13])),
            _ => return Ok(false),
        };
        let cluster = self.sector * spc;
        let units = sectors / spc;
        let record_size = |code: u8| {
            let bytes = match code {
                1..=127 => cluster * u64::from(code),
                240..=247 => 1 << (256 - u32::from(code)),
                _ => return None,
            };
            ((self.sector..=65536).contains(&bytes) && bytes.is_power_of_two()).then_some(bytes)
        };
        let Some(size) = record_size(b[64]) else {
            return Ok(false);
        };
        let need = size.div_ceil(cluster);
        if cluster > 2 << 20
            || record_size(b[68]).is_none()
            || mft.abs_diff(mirror) < need
            || [mft, mirror]
                .iter()
                .any(|&n| n == 0 || n >= units || units - n < need)
        {
            return Ok(false);
        }
        // Both locations should contain a protected copy of FILE record zero.
        let mut r = vec![0; size as usize];
        for n in [mft, mirror] {
            self.disk.read_at(n * cluster, &mut r)?;
            if !mft_record(&mut r, mft, need, units) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn copies(&self) -> io::Result<Vec<BootRecord>> {
        let mut copies = Vec::new();
        let ss = self.sector as usize;
        let mut front = vec![0; self.blocks.min(32) as usize * ss];
        self.disk.read_at(0, &mut front)?;
        let named = le16(&front, 50);
        let mut extra = vec![0; ss];
        let mut check_fat = |at, sector: &[u8]| -> io::Result<()> {
            if let Some(other) = self.fat32(sector, at)? {
                copies.push(BootRecord {
                    kind: Kind::Fat32,
                    at,
                    other,
                    bytes: sector.to_vec(),
                });
            }
            Ok(())
        };
        for (at, sector) in front.chunks_exact(ss).enumerate() {
            check_fat(at as u64, sector)?;
        }
        if (32..self.blocks).contains(&named) && named != 0xffff {
            self.disk.read_at(named * self.sector, &mut extra)?;
            check_fat(named, &extra)?;
        }
        let last = self.blocks - 1;
        self.disk.read_at(last * self.sector, &mut extra)?;
        for (at, other, b) in [(0, last, &front[..ss]), (last, 0, &extra[..])] {
            if self.ntfs(b)? {
                copies.push(BootRecord {
                    kind: Kind::Ntfs,
                    at,
                    other,
                    bytes: b.to_vec(),
                });
            }
        }
        for (at, other, b) in [
            (0, 12, &front[..12 * ss]),
            (12, 0, &front[12 * ss..24 * ss]),
        ] {
            if self.exfat(b)? {
                copies.push(BootRecord {
                    kind: Kind::Exfat,
                    at,
                    other,
                    bytes: b.to_vec(),
                });
            }
        }
        Ok(copies)
    }
}

fn mft_record(r: &mut [u8], mft: u64, need: u64, units: u64) -> bool {
    // The update sequence protects each 512-byte stride even on 4K media.
    let usa = le16(r, 4) as usize;
    let count = le16(r, 6) as usize;
    let mut attr = le16(r, 20) as usize;
    let used = le32(r, 24) as usize;
    if &r[..4] != b"FILE"
        || usa < 42
        || !usa.is_multiple_of(2)
        || count != 1 + r.len() / 512
        || usa + count * 2 > 510
        || attr < usa + count * 2
        || !attr.is_multiple_of(8)
        || le16(r, 22) & 3 != 1
        || used > r.len()
        || attr + 24 > used
        || le32(r, 28) as usize != r.len()
        || le64(r, 32) != 0
        || (usa >= 48 && le32(r, 44) != 0)
    {
        return false;
    }
    let seq = le16(r, usa);
    if !(1..0xffff).contains(&seq) {
        return false;
    }
    for i in 1..count {
        let tail = i * 512 - 2;
        if le16(r, tail) != seq {
            return false;
        }
        let saved = usa + 2 * i;
        r.copy_within(saved..saved + 2, tail);
    }

    // Both copies of record zero must point back to the real $MFT. Checking
    // FILE signatures alone would also accept swapped MFT and mirror pointers.
    while attr + 24 <= used {
        let ty = le32(r, attr);
        let len = le32(r, attr + 4) as usize;
        if matches!(ty, 0 | 0xffff_ffff) || len < 24 || len > used - attr || !len.is_multiple_of(8)
        {
            return false;
        }
        let a = &r[attr..attr + len];
        if ty == 0x80 && a[9] == 0 {
            if a[8] != 1 || len < 64 || le16(a, 12) != 0 || le64(a, 16) != 0 {
                return false;
            }
            let p = le16(a, 32) as usize;
            if !(64..len).contains(&p) {
                return false;
            }
            let width = (a[p] & 15) as usize;
            let delta = (a[p] >> 4) as usize;
            let last = p + width + delta;
            if !(1..=8).contains(&width)
                || !(1..=8).contains(&delta)
                || last + 1 >= len
                || a[last] & 0x80 != 0
            {
                return false;
            }
            let number =
                |field: &[u8]| field.iter().rev().fold(0u64, |n, &b| n << 8 | u64::from(b));
            let clusters = number(&a[p + 1..=p + width]);
            return (need..=units - mft).contains(&clusters)
                && clusters - 1 <= le64(a, 24)
                && number(&a[p + width + 1..=last]) == mft;
        }
        attr += len;
    }
    false
}

impl BootRecord {
    fn name(&self) -> &'static str {
        match self.kind {
            Kind::Fat32 => "FAT32",
            Kind::Exfat => "exFAT",
            Kind::Ntfs => "NTFS",
        }
    }

    fn replacement(&self, volume: &Volume<'_>) -> io::Result<Vec<u8>> {
        let ss = volume.sector as usize;
        let mut old = vec![0; self.bytes.len()];
        volume.disk.read_at(self.other * volume.sector, &mut old)?;
        let mut new = self.bytes.clone();
        let header = &old[..ss];
        let blank = header.iter().all(|&x| x == 0) || header.iter().all(|&x| x == 255);
        if self.other == 0 {
            // A wiped first sector can also belong to a partition table or
            // another filesystem whose metadata starts farther into the disk.
            let mut prefix = [0; 2048];
            let mut next = [0; 8];
            volume.disk.read_at(0, &mut prefix)?;
            volume.disk.read_at(volume.sector, &mut next)?;
            if &next == b"EFI PART"
                || crate::disk::filesystem(&prefix).is_some_and(|(name, _)| name != self.name())
            {
                return Err(invalid(
                    "another volume or partition table occupies the selected range",
                ));
            }
        }
        if !blank {
            // Do not replace an unrelated boot sector with a stale backup.
            // A changed OEM ID can indicate an encrypted or reformatted volume.
            let (params, serial) = match self.kind {
                Kind::Fat32 => (11..52, 67..71),
                Kind::Ntfs => (11..72, 72..80),
                Kind::Exfat => (64..106, 100..104),
            };
            let same_serial = header[serial.clone()] == new[serial.clone()];
            let same_id = header[3..11] == new[3..11] && same_serial;
            let same_params = header[params.clone()] == new[params];
            let conflicting = crate::disk::filesystem(header)
                .is_some_and(|(name, size)| name != self.name() || size != volume.disk.len());
            // A signed primary may deliberately disable or relocate its
            // backup. A second exFAT table may mean an active transaction.
            let incompatible = signed(header)
                && same_id
                && match self.kind {
                    Kind::Fat32 => le16(header, 50) != le16(&new, 50),
                    Kind::Exfat => header[110] == 2,
                    Kind::Ntfs => false,
                };
            if conflicting
                || incompatible
                || matches!(&header[3..11], b"-FVE-FS-" | b"ReFS    ")
                || (!same_serial && header[serial].iter().any(|&n| n != 0))
                || !(same_id || same_params)
            {
                return Err(invalid(
                    "damaged boot sector has conflicting or insufficient volume evidence",
                ));
            }
            // Preserve live, unchecked exFAT fields when they can be identified.
            // In particular a stale backup must not clear a known dirty flag.
            if self.kind == Kind::Exfat && self.other == 0 && same_id {
                new[106] |= old[106] & 0x0e;
                if matches!(old[112], 0..=100 | 255) {
                    new[112] = old[112];
                }
            }
        }
        Ok(new)
    }
}

impl<'a> Volume<'a> {
    fn open(
        source: &'a Snapshot,
        base: u64,
        length: u64,
        sector: u32,
        cancel: &'a Cancel,
    ) -> io::Result<Self> {
        let sector = u64::from(sector);
        if !matches!(sector, 512 | 1024 | 2048 | 4096)
            || !base.is_multiple_of(sector)
            || !length.is_multiple_of(sector)
            || length < 24 * sector
            || base.checked_add(length).is_none_or(|end| end > source.size)
        {
            return Err(invalid(
                "expected an aligned, in-bounds volume of at least 24 logical sectors",
            ));
        }
        Ok(Self {
            disk: View::new(&source.file, base, length, cancel)?,
            sector,
            blocks: length / sector,
            start: base / sector,
        })
    }

    // All patches use volume-relative byte positions, never host file offsets.
    fn publish(
        &self,
        source: &Snapshot,
        destination: &Path,
        patches: &[(u64, &[u8])],
        cancel: &Cancel,
        verify: impl FnOnce(&Volume<'_>) -> io::Result<()>,
    ) -> io::Result<()> {
        source.check()?;
        if destination.try_exists()? {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let parent = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut out = tempfile::NamedTempFile::new_in(parent)?;
        let input = View::new(&source.file, 0, source.size, cancel)?;
        let mut input = io::BufReader::with_capacity(256 * 1024, input);
        if io::copy(&mut input, &mut out)? != source.size {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let base = self.start * self.sector;
        for &(offset, bytes) in patches {
            if offset
                .checked_add(bytes.len() as u64)
                .is_none_or(|end| end > self.disk.len())
            {
                return Err(invalid("repair exceeds volume"));
            }
            out.seek(SeekFrom::Start(base + offset))?;
            for chunk in bytes.chunks(256 << 10) {
                if cancel.cancelled() {
                    return Err(io::Error::other("cancelled"));
                }
                out.write_all(chunk)?;
            }
        }
        out.as_file().sync_all()?;
        if out.as_file().metadata()?.len() != source.size {
            return Err(io::Error::other("repaired image changed size"));
        }
        verify(&Volume {
            disk: View::new(out.as_file(), base, self.disk.len(), cancel)?,
            ..*self
        })?;
        source.check()?;
        if cancel.cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        out.persist_noclobber(destination).map_err(|e| e.error)?;
        Ok(())
    }
}

impl Volume<'_> {
    // A deep scan may locate a backup past sector 31 even if the primary's
    // pointer was erased. Bound the fallback by FAT32's u16 reserved count.
    fn later_fat32(&self, copies: &mut Vec<BootRecord>) -> io::Result<()> {
        let end = match copies.as_slice() {
            [] => self.blocks.min(u64::from(u16::MAX)),
            [first, ..] if copies.iter().all(|c| c.kind == Kind::Fat32) => le16(&first.bytes, 14),
            _ => return Ok(()),
        };
        if end <= 32 {
            return Ok(());
        }
        let mut window = vec![0u8; 256 << 10];
        let mut probes = 0;
        let mut at = 32;
        while at < end {
            let n = ((end - at) * self.sector).min(window.len() as u64) as usize;
            self.disk.read_at(at * self.sector, &mut window[..n])?;
            for sector in window[..n].chunks_exact(self.sector as usize) {
                let index = at;
                at += 1;
                if !signed(sector)
                    || le16(sector, 50) != index
                    || copies.iter().any(|copy| copy.at == index)
                {
                    continue;
                }
                probes += 1;
                if probes > 128 {
                    return Err(invalid("too many possible FAT32 backups"));
                }
                if let Some(other) = self.fat32(sector, index)? {
                    if !copies.is_empty() {
                        return Err(invalid("competing FAT32 backups"));
                    }
                    copies.push(BootRecord {
                        kind: Kind::Fat32,
                        at: index,
                        other,
                        bytes: sector.to_vec(),
                    });
                }
            }
        }
        Ok(())
    }
}

// Type 0x07 also covers exFAT. A surviving boot record, even at a
// different location, blocks the MBR script's NTFS reconstruction.
pub(crate) fn check_missing_boot(
    source: &Snapshot,
    base: u64,
    length: u64,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<()> {
    let volume = Volume::open(source, base, length, sector, cancel)?;
    let mut copies = volume.copies()?;
    volume.later_fat32(&mut copies)?;
    if !copies.is_empty() {
        return Err(invalid(
            "a boot record survives, check boot records before reconstruction",
        ));
    }
    Ok(())
}

pub(crate) struct BootStatus {
    pub filesystem: &'static str,
    pub primary_valid: bool,
    pub backup: Option<(u64, bool)>,
}

// Inspect both sides without selecting a repair donor. Use the same
// independent metadata checks even if just one boot copy survives.
pub(crate) fn inspect(
    source: &Snapshot,
    base: u64,
    length: u64,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<BootStatus> {
    let volume = Volume::open(source, base, length, sector, cancel)?;
    let mut copies = volume.copies()?;
    if copies.is_empty() {
        // FAT12/16 has only one boot sector and a fixed-size root.
        let mut b = [0; 512];
        volume.disk.read_at(0, &mut b)?;
        if let Some((filesystem @ ("FAT12" | "FAT16"), size)) = crate::disk::filesystem(&b)
            && size == length
            && signed(&b)
            && le16(&b, 11) == volume.sector
            && le16(&b, 17) > 0
            && le16(&b, 22) > 0
            && volume.matches_offset(le32(&b, 28))
        {
            return Ok(BootStatus {
                filesystem,
                primary_valid: true,
                backup: None,
            });
        }
    }
    volume.later_fat32(&mut copies)?;
    let (record, both) = match copies.as_slice() {
        [one] => (one, false),
        [a, b] if a.kind == b.kind && a.at == b.other && b.at == a.other => (a, true),
        [] => {
            return Err(invalid(
                "no supported boot record validates in the selected volume",
            ));
        }
        _ => return Err(invalid("conflicting volume boot records")),
    };
    Ok(BootStatus {
        filesystem: record.name(),
        primary_valid: both || record.at == 0,
        backup: Some((
            record.at.max(record.other) * volume.sector,
            both || record.at != 0,
        )),
    })
}

/// Share repair's donor checks with read-only filesystem access. Select
/// only a unique backup. Never fall through to another filesystem probe.
pub(crate) fn from_backup(
    source: Snapshot,
    base: u64,
    length: u64,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<(Snapshot, crate::filesystem::Filesystem)> {
    let (_, bytes, reader) = checked_backup(&source, base, length, sector, cancel)?;
    Ok((source.with_volume_boot(base, length, bytes)?, reader))
}

/// Recheck the complete donor set, including conflicting volume identities.
/// Returns the absolute record offset, replacement bytes and reader family.
pub(crate) fn checked_backup(
    source: &Snapshot,
    base: u64,
    length: u64,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<(u64, Vec<u8>, crate::filesystem::Filesystem)> {
    use crate::filesystem::Filesystem;
    let volume = Volume::open(source, base, length, sector, cancel)?;
    let mut copies = volume.copies()?;
    volume.later_fat32(&mut copies)?;
    let backup = match copies.as_slice() {
        [only] if only.other == 0 && only.at != 0 => only,
        [] => {
            return Err(invalid(
                "no backup validates against the selected volume and metadata",
            ));
        }
        [_] => {
            return Err(invalid(
                "only the primary boot record validates, omit --use-backup",
            ));
        }
        _ => {
            return Err(invalid(
                "multiple valid boot records, refusing to choose a backup",
            ));
        }
    };
    let reader = match backup.kind {
        Kind::Fat32 => Filesystem::Fat,
        Kind::Exfat => Filesystem::Exfat,
        Kind::Ntfs => Filesystem::Ntfs,
    };
    let bytes = backup.replacement(&volume)?;
    Ok((base + backup.at * volume.sector, bytes, reader))
}

/// Restore the primary or backup FAT32, NTFS or exFAT boot record in a new
/// whole-image copy. `base` and `length` delimit one exact volume in bytes.
/// `sector` is its logical sector size. One valid copy is required, or
/// identical FAT32 boot sectors with unambiguous companion sector damage.
/// Returns a description with the absolute byte addresses of both copies.
pub fn repair(
    image: &Path,
    destination: &Path,
    base: u64,
    length: u64,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<String> {
    repair_in(
        &Snapshot::open(image)?,
        destination,
        base,
        length,
        sector,
        cancel,
        None,
    )
}

pub(crate) fn repair_in(
    source: &Snapshot,
    destination: &Path,
    base: u64,
    length: u64,
    sector: u32,
    cancel: &Cancel,
    required: Option<(Kind, Donor)>,
) -> io::Result<String> {
    let volume = Volume::open(source, base, length, sector, cancel)?;
    let sector = volume.sector;
    let mut copies = volume.copies()?;
    if matches!(required, None | Some((Kind::Fat32, _))) {
        volume.later_fat32(&mut copies)?;
    }
    let (donor, boot, changes) = match copies.as_slice() {
        [] => {
            return Err(invalid(
                "no supported boot record validates against the selected volume and its metadata",
            ));
        }
        [only] => (only, only.replacement(&volume)?, only.companions(&volume)?),
        [a, b]
            if a.kind == Kind::Fat32
                && a.kind == b.kind
                && a.at == b.other
                && a.other == b.at
                && a.bytes == b.bytes =>
        {
            let ab = a.companions(&volume)?;
            let ba = b.companions(&volume)?;
            match (ab.is_empty(), ba.is_empty()) {
                (false, true) => (a, Vec::new(), ab),
                (true, false) => (b, Vec::new(), ba),
                _ => {
                    return Err(invalid(
                        "both FAT32 boot records validate, no unique companion repair",
                    ));
                }
            }
        }
        [a, b] if a.kind == b.kind && a.at == b.other && a.other == b.at => {
            return Err(invalid(
                "both boot records validate, refusing to choose between them",
            ));
        }
        _ => return Err(invalid("conflicting volume boot records")),
    };
    if let Some((kind, side)) = required {
        if donor.kind != kind {
            return Err(invalid(
                "boot repair does not match the selected filesystem",
            ));
        }
        if (donor.at == 0) != (side == Donor::Original) {
            return Err(invalid(
                "the requested boot repair direction is unsupported by the surviving metadata",
            ));
        }
    }
    let from = base + donor.at * sector;
    let to = base + donor.other * sector;
    let expected = if boot.is_empty() { &donor.bytes } else { &boot };
    let mut patches = Vec::new();
    if !boot.is_empty() {
        patches.push((to - base, boot.as_slice()));
    }
    patches.extend(changes.iter().map(|(offset, b)| (*offset, b.as_slice())));
    volume.publish(source, destination, &patches, cancel, |staged| {
        let verified = staged.copies()?;
        if verified.len() != 2
            || !verified.iter().any(|c| {
                c.kind == donor.kind
                    && c.at == donor.at
                    && c.other == donor.other
                    && c.bytes == donor.bytes
            })
            || !verified.iter().any(|c| {
                c.kind == donor.kind
                    && c.at == donor.other
                    && c.other == donor.at
                    && c.bytes == *expected
            })
        {
            return Err(io::Error::other(
                "repaired boot records failed read-back validation",
            ));
        }
        for (at, bytes) in &changes {
            let mut readback = vec![0; bytes.len()];
            staged.disk.read_at(*at, &mut readback)?;
            if readback != *bytes {
                return Err(io::Error::other("FAT32 companion read-back mismatch"));
            }
        }
        Ok(())
    })?;
    let side = if donor.other == 0 {
        "primary"
    } else {
        "backup"
    };
    let mut report = format!("Restored {} {side}", donor.name());
    if !boot.is_empty() {
        report.push_str(&format!(
            " boot record at byte {to} from byte {from} ({} bytes)",
            boot.len()
        ));
    }
    for (at, _) in changes {
        let rel = at - donor.other * sector;
        let name = if rel == sector {
            "FSInfo"
        } else {
            "third boot sector"
        };
        report.push_str(&format!(
            " {name} at byte {} from byte {}",
            base + at,
            from + rel
        ));
    }
    Ok(report)
}
