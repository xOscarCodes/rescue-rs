//! FAT12/16/32 reconstruction and comparison. A damaged table never supplies
//! geometry for its own repair. Rebuilding a lost BPB requires equal tables.
use super::{Cancel, Path, Snapshot, Volume, invalid, io, le16, le32, signed};

mod rebuild;
mod root;
mod tree;
pub use rebuild::rebuild_fat;
pub(crate) use rebuild::rebuild_fat_in;
pub use root::init_fat_root;
pub(crate) use root::init_fat_root_in;
use tree::Evidence;

// Bound paired allocations and the directory walk independently.
const MAX_TABLE: u64 = 64 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fat {
    // All offsets and sizes are in bytes relative to the selected volume.
    first: u64,
    bytes: u64,
    fixed: u64,
    unit: u64,
    count: u64,
    root: u64,
    bits: u32,
    media: u8,
}

impl Fat {
    fn heap(self) -> u64 {
        self.first + 2 * self.bytes + self.fixed
    }

    fn fits(self, v: &Volume<'_>) -> bool {
        let kind_ok = match self.bits {
            12 => (1..4085).contains(&self.count),
            16 => (4085..65525).contains(&self.count),
            32 => self.count <= 0x0fff_fff5 && self.cluster(self.root),
            _ => false,
        };
        kind_ok
            && self.first >= v.sector
            && self.bytes <= MAX_TABLE
            && (self.count + 2) * u64::from(self.bits) <= self.bytes * 8
            && self.unit.is_power_of_two()
            && self.heap() < v.disk.len()
            && (v.disk.len() - self.heap()) / self.unit == self.count
            && matches!(self.media, 0xf0 | 0xf8..=0xff)
    }

    fn parse(v: &Volume<'_>, b: &[u8]) -> io::Result<Self> {
        let first = le16(b, 14) * v.sector;
        let fixed = le16(b, 17) * 32;
        let unit = u64::from(b[13]) * v.sector;
        let fat32 = fixed == 0;
        let size = if fat32 { le32(b, 36) } else { le16(b, 22) };
        let bytes = size * v.sector;
        let heap = first + 2 * bytes + fixed;
        let total = match (le16(b, 19), le32(b, 32)) {
            (n, 0) | (0, n) => n,
            _ => return Err(invalid("conflicting FAT volume lengths")),
        };
        if !signed(b)
            || matches!(
                &b[3..11],
                b"EXFAT   " | b"NTFS    " | b"-FVE-FS-" | b"ReFS    "
            )
            || le16(b, 11) != v.sector
            || !v.matches_offset(le32(b, 28))
            || total != v.blocks
            || unit == 0
            || b[16] != 2
            || !fixed.is_multiple_of(v.sector)
            || (fat32 && (le16(b, 22) != 0 || le32(b, 40) != 0))
            || heap >= v.disk.len()
        {
            return Err(invalid(
                "expected a matching FAT boot sector with two mirrored tables",
            ));
        }
        let count = (v.disk.len() - heap) / unit;
        let fat = Self {
            first,
            bytes,
            fixed,
            unit,
            count,
            root: if fat32 { le32(b, 44) } else { 0 },
            bits: if fat32 {
                32
            } else if count < 4085 {
                12
            } else {
                16
            },
            media: b[21],
        };
        if !fat.fits(v) {
            return Err(invalid(
                "inconsistent cluster count or FAT exceeds 64 MiB limit",
            ));
        }
        if fat32 {
            let info = le16(b, 48);
            let backup = le16(b, 50);
            let reserved = first / v.sector;
            if (info != 0xffff && info >= reserved)
                || (!matches!(backup, 0 | 0xffff) && (backup == info || backup >= reserved))
            {
                return Err(invalid("invalid FAT32 reserved sector layout"));
            }
            if !matches!(backup, 0 | 0xffff) {
                let mut mirror = vec![0; v.sector as usize];
                v.disk.read_at(backup * v.sector, &mut mirror)?;
                if mirror != b {
                    return Err(invalid(
                        "FAT32 boot records differ, check boot records first",
                    ));
                }
            }
        }
        Ok(fat)
    }

    fn entry(self, t: &[u8], n: u64) -> u64 {
        let i = n as usize;
        match self.bits {
            12 => (le16(t, i * 3 / 2) >> ((i % 2) * 4)) & 0xfff,
            16 => le16(t, i * 2),
            _ => le32(t, i * 4) & 0x0fff_ffff,
        }
    }

    fn mask(self) -> u64 {
        (1 << self.bits.min(28)) - 1
    }

    fn valid_status(self, t: &[u8]) -> bool {
        // Ignore only the two volume status bits in reserved entry 1.
        let status = match self.bits {
            16 => 0xc000,
            32 => 0x0c00_0000,
            _ => 0,
        };
        self.entry(t, 1) | status == self.mask()
    }

    fn header(self, t: &[u8]) -> bool {
        self.entry(t, 0) == (self.mask() & !255) | u64::from(self.media) && self.valid_status(t)
    }

    fn cluster(self, n: u64) -> bool {
        (2..self.count + 2).contains(&n) && n < self.mask() - 15
    }

    fn eoc(self, n: u64) -> bool {
        n >= self.mask() - 7
    }

    fn tables(self, v: &Volume<'_>) -> io::Result<[Vec<u8>; 2]> {
        let mut a = vec![0; self.bytes as usize];
        let mut b = vec![0; self.bytes as usize];
        v.disk.read_at(self.first, &mut a)?;
        v.disk.read_at(self.first + self.bytes, &mut b)?;
        Ok([a, b])
    }

    // Only propagate differences attributable to invalid entries or a
    // missing link required by the live tree. Never arbitrate two plausible
    // destinations, discard a bad-cluster marker, or rewrite padding.
    fn decisive(self, good: &[u8], bad: &[u8]) -> bool {
        let used = ((self.count + 2) * u64::from(self.bits)).div_ceil(8) as usize;
        if good[used..] != bad[used..]
            || (self.bits == 12
                && self.count % 2 == 1
                && (good[used - 1] ^ bad[used - 1]) & 0xf0 != 0)
            || (self.bits == 32 && (3..used).step_by(4).any(|i| (good[i] ^ bad[i]) & 0xf0 != 0))
        {
            return false;
        }
        if self.entry(good, 1) != self.entry(bad, 1) && self.valid_status(bad) {
            return false;
        }
        for i in 2..self.count + 2 {
            let a = self.entry(good, i);
            let b = self.entry(bad, i);
            if a != b
                && (a == self.mask() - 8
                    || b == self.mask() - 8
                    || (b != i && (self.cluster(b) || self.eoc(b))))
            {
                return false;
            }
        }
        true
    }
}

struct Comparison {
    fat: Fat,
    tables: [Vec<u8>; 2],
    checked: [Option<Evidence>; 2],
    differences: usize,
}

impl Comparison {
    fn read(v: &Volume<'_>) -> io::Result<Self> {
        let mut boot = vec![0; v.sector as usize];
        v.disk.read_at(0, &mut boot)?;
        let fat = Fat::parse(v, &boot)?;
        let tables = fat.tables(v)?;
        let differences = tables[0]
            .chunks_exact(v.sector as usize)
            .zip(tables[1].chunks_exact(v.sector as usize))
            .filter(|(a, b)| a != b)
            .count();
        let a = fat.audit(v, &tables[0])?;
        let b = if differences == 0 {
            a
        } else {
            fat.audit(v, &tables[1])?
        };
        Ok(Self {
            fat,
            tables,
            checked: [a, b],
            differences,
        })
    }

    fn donor(&self) -> Option<usize> {
        let n = match self.checked {
            [Some(_), None] => 0,
            [None, Some(_)] => 1,
            _ => return None,
        };
        self.fat
            .decisive(&self.tables[n], &self.tables[1 - n])
            .then_some(n)
    }
}

/// A scripted partition write must not rely on a boot sector alone.
pub(crate) fn check_fat_in(
    source: &Snapshot,
    base: u64,
    length: u64,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<()> {
    let v = Volume::open(source, base, length, sector, cancel)?;
    let c = Comparison::read(&v)?;
    if c.differences != 0 || c.checked[0].is_none() {
        return Err(invalid(
            "partition candidate needs consistent FAT mirrors and a valid live tree",
        ));
    }
    Ok(())
}

/// Compare two mirrored FATs read-only. The selected range must exactly
/// match the volume in the primary boot sector. Positions are absolute bytes.
pub fn compare_fat(
    image: &Path,
    base: u64,
    length: u64,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<String> {
    Ok(compare_fat_report(image, base, length, sector, cancel)?.0)
}

/// Return the inspection summary and whether there is a unique donor.
/// Repair repeats the checks against a newly opened snapshot.
pub fn compare_fat_report(
    image: &Path,
    base: u64,
    length: u64,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<(String, bool)> {
    let source = Snapshot::open(image)?;
    let v = Volume::open(&source, base, length, sector, cancel)?;
    let c = Comparison::read(&v)?;
    let a = base + c.fat.first;
    let b = a + c.fat.bytes;
    let status = c
        .checked
        .map(|e| if e.is_some() { "passed" } else { "failed" });
    let donor = c.donor();
    let advice = match donor {
        Some(0) => "table 1 can repair table 2",
        Some(_) => "table 2 can repair table 1",
        _ if c.differences == 0 => "identical tables",
        _ => "no unambiguous repair",
    };
    source.check()?;
    if cancel.cancelled() {
        return Err(io::Error::other("cancelled"));
    }
    Ok((
        format!(
            "FAT{} table 1 at byte {a} {}, table 2 at byte {b} {}, {} differing sector{}, {advice}",
            c.fat.bits,
            status[0],
            status[1],
            c.differences,
            if c.differences == 1 { "" } else { "s" }
        ),
        donor.is_some(),
    ))
}

/// Repair a uniquely damaged FAT mirror on a new whole-image copy using
/// the other table and the live directory tree. Never writes to the input.
pub fn repair_fat(
    image: &Path,
    destination: &Path,
    base: u64,
    length: u64,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<String> {
    repair_fat_in(
        &Snapshot::open(image)?,
        destination,
        base,
        length,
        sector,
        cancel,
    )
}

pub(crate) fn repair_fat_in(
    source: &Snapshot,
    destination: &Path,
    base: u64,
    length: u64,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<String> {
    let v = Volume::open(source, base, length, sector, cancel)?;
    let c = Comparison::read(&v)?;
    let donor = c
        .donor()
        .ok_or_else(|| invalid("FAT copies identical, inconsistent or ambiguous"))?;
    let offset = c.fat.first + (1 - donor) as u64 * c.fat.bytes;
    let good = &c.tables[donor];
    v.publish(source, destination, &[(offset, good)], cancel, |staged| {
        verify(staged, c.fat, good)
    })?;
    Ok(format!(
        "Restored FAT{} table {} at byte {} from table {} ({} differing sector{})",
        c.fat.bits,
        2 - donor,
        base + offset,
        donor + 1,
        c.differences,
        if c.differences == 1 { "" } else { "s" }
    ))
}

fn verify_tables(v: &Volume<'_>, fat: Fat, expected: &[u8]) -> io::Result<()> {
    let mut boot = vec![0; v.sector as usize];
    v.disk.read_at(0, &mut boot)?;
    if Fat::parse(v, &boot)? != fat {
        return Err(io::Error::other("FAT geometry changed during repair"));
    }
    let mut buf = vec![0; 256 << 10];
    for start in [fat.first, fat.first + fat.bytes] {
        for (i, chunk) in expected.chunks(buf.len()).enumerate() {
            v.disk
                .read_at(start + (i * buf.len()) as u64, &mut buf[..chunk.len()])?;
            if &buf[..chunk.len()] != chunk {
                return Err(io::Error::other("FAT read-back mismatch"));
            }
        }
    }
    Ok(())
}

fn verify(v: &Volume<'_>, fat: Fat, expected: &[u8]) -> io::Result<()> {
    verify_tables(v, fat, expected)?;
    if fat.audit(v, expected)?.is_none() {
        return Err(io::Error::other("FAT tree failed read-back validation"));
    }
    Ok(())
}
