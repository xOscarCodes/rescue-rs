//! Infer geometry from the distance between matching FATs and the cluster
//! numbers stored in directories. Unlike an interactive rebuild, never guess
//! a default root length or resolve a tie by the order of discovery.
use super::{Cancel, Evidence, Fat, Path, Snapshot, Volume, invalid, io, le16, le32, tree, verify};

const MAX_RESERVED: u64 = 4096;

fn blank(b: &[u8]) -> bool {
    b.iter().all(|&x| x == 0) || b.iter().all(|&x| x == 0xff)
}

fn fsinfo(b: &[u8]) -> bool {
    le32(b, 0) == 0x4161_5252 && le32(b, 484) == 0x6141_7272 && le32(b, 508) == 0xaa55_0000
}

// Bound search even on an image full of plausible table headers. Examine
// all matching pairs in range, including nonstandard reserved lengths.
fn pairs(v: &Volume<'_>) -> io::Result<Vec<Fat>> {
    let max_bytes = super::MAX_TABLE.min((v.blocks + 2) * 4 + 128 * v.sector);
    let end = v.blocks.min(MAX_RESERVED + max_bytes / v.sector + 1);
    let mut buf = vec![0; 256 << 10];
    let mut heads = Vec::new();
    let mut pairs = Vec::new();
    let mut at = v.sector;
    while at < end * v.sector {
        let size = (end * v.sector - at).min(buf.len() as u64) as usize;
        v.disk.read_at(at, &mut buf[..size])?;
        for b in buf[..size].chunks_exact(v.sector as usize) {
            if matches!(b[0], 0xf0 | 0xf8..=0xfe) && b[1..3] == [0xff, 0xff] {
                let key: [u8; 12] = b[..12].try_into().unwrap();
                for &(first, header) in &heads {
                    let bytes = at - first;
                    if header == key && bytes <= max_bytes && at + bytes < v.disk.len() {
                        if pairs.len() >= 16 {
                            return Err(invalid("too many candidate FAT pairs"));
                        }
                        pairs.push(Fat {
                            first,
                            bytes,
                            fixed: 0,
                            unit: 0,
                            count: 0,
                            root: 0,
                            bits: 0,
                            media: b[0],
                        });
                    }
                }
                if at <= MAX_RESERVED * v.sector {
                    if heads.len() >= 128 {
                        return Err(invalid("too many candidate FAT headers"));
                    }
                    heads.push((at, key));
                }
            }
            at += v.sector;
        }
    }
    Ok(pairs)
}

struct Candidate {
    fat: Fat,
    evidence: Evidence,
    table: Vec<u8>,
}

#[derive(Default)]
struct Search {
    found: Option<Candidate>,
    tried: u32,
}

impl Search {
    fn consider(&mut self, v: &Volume<'_>, mut fat: Fat, t: &[u8]) -> io::Result<()> {
        if fat.heap() >= v.disk.len() {
            return Ok(());
        }
        fat.count = (v.disk.len() - fat.heap()) / fat.unit;
        // A fixed root classifies a FAT12/16 volume by cluster count.
        if fat.fixed > 0 {
            fat.bits = if fat.count < 4085 { 12 } else { 16 };
        }
        if !fat.fits(v) || !fat.header(t) {
            return Ok(());
        }
        // Allow one cluster of formatter alignment plus sector rounding.
        let need = ((fat.count + 2) * u64::from(fat.bits)).div_ceil(8);
        if fat.bytes - need > fat.unit + v.sector {
            return Ok(());
        }
        self.tried += 1;
        if self.tried > 32 {
            return Err(invalid("too many possible FAT layouts"));
        }
        let Some(evidence) = fat.audit(v, t)? else {
            return Ok(());
        };
        if evidence.dirs == 0 && evidence.files == 0 {
            return Ok(());
        }
        if self.found.is_some() {
            return Err(invalid("multiple FAT layouts match the directory tree"));
        }
        self.found = Some(Candidate {
            fat,
            evidence,
            table: t.to_vec(),
        });
        Ok(())
    }

    fn fixed_root(&mut self, v: &Volume<'_>, mut fat: Fat, t: &[u8]) -> io::Result<()> {
        let after = fat.heap();
        let max = (u64::from(u16::MAX) * 32).min(v.disk.len() - after) / v.sector * v.sector;
        let mut buf = vec![0; max as usize];
        v.disk.read_at(after, &mut buf)?;
        // A direct child anchors the otherwise unknown end of the fixed
        // root. Later children and all live chains must agree independently.
        let Some((index, entry)) = buf
            .as_chunks::<32>()
            .0
            .iter()
            .enumerate()
            .take_while(|(_, e)| e[0] != 0)
            .find(|(_, e)| e[0] != 0xe5 && e[11] & 0x18 == 0x10)
        else {
            return Ok(());
        };
        let child = tree::cluster(entry);
        if !(2..0xfff0).contains(&child) {
            return Ok(());
        }
        let min = ((index as u64 + 1) * 32).div_ceil(v.sector) * v.sector;
        for shift in 0..=7 {
            fat.unit = v.sector << shift;
            let start = after + (child - 2) * fat.unit;
            if start + min >= v.disk.len() {
                continue;
            }
            let len = max.min(v.disk.len() - start - v.sector);
            v.disk.read_at(start + v.sector, &mut buf[..len as usize])?;
            for (i, b) in buf[..len as usize]
                .chunks_exact(v.sector as usize)
                .enumerate()
            {
                fat.fixed = (i as u64 + 1) * v.sector;
                if fat.fixed >= min && tree::dots(b, child, 0) {
                    self.consider(v, fat, t)?;
                }
            }
        }
        Ok(())
    }

    fn infer(v: &Volume<'_>) -> io::Result<Candidate> {
        let mut search = Self::default();
        for mut fat in pairs(v)? {
            let [a, b] = fat.tables(v)?;
            if a != b {
                continue;
            }
            drop(b);
            if fat.bytes / v.sector <= u64::from(u16::MAX) {
                search.fixed_root(v, fat, &a)?;
            }
            // Without a surviving BPB only accept a conventional FAT32
            // root at cluster two, checked against every allocated chain.
            fat.bits = 32;
            fat.root = 2;
            for shift in 0..=7 {
                fat.unit = v.sector << shift;
                search.consider(v, fat, &a)?;
            }
        }
        search
            .found
            .ok_or_else(|| invalid("insufficient matching FAT and directory evidence"))
    }
}

fn put16(b: &mut [u8], at: usize, n: u64) {
    b[at..at + 2].copy_from_slice(&(n as u16).to_le_bytes());
}

fn put32(b: &mut [u8], at: usize, n: u64) {
    b[at..at + 4].copy_from_slice(&(n as u32).to_le_bytes());
}

impl Candidate {
    // With an otherwise intact BPB, an erased signature is recoverable even
    // without subdirectories. Preserve the original identity and boot bytes.
    fn signature(v: &Volume<'_>, old: &[u8]) -> io::Result<(Self, Vec<u8>)> {
        if !blank(&old[510..512]) || le16(old, 17) == 0 {
            return Err(invalid(
                "expected a blank primary or missing FAT12/16 boot signature",
            ));
        }
        let mut b = old.to_vec();
        b[510..512].copy_from_slice(&[0x55, 0xaa]);
        let fat = Fat::parse(v, &b)?;
        let [table, mirror] = fat.tables(v)?;
        if table != mirror {
            return Err(invalid("FAT copies differ"));
        }
        let evidence = fat
            .audit(v, &table)?
            .ok_or_else(|| invalid("invalid FAT directory tree"))?;
        if evidence.dirs == 0 && evidence.files == 0 {
            return Err(invalid("no live files or directories to confirm the FAT"));
        }
        Ok((
            Self {
                fat,
                evidence,
                table,
            },
            b,
        ))
    }

    fn sector(&self, v: &Volume<'_>) -> io::Result<Vec<u8>> {
        let f = self.fat;
        let mut b = vec![0; v.sector as usize];
        let reserved = f.first / v.sector;
        // A primary with no surviving parameters cannot name a nonstandard
        // backup. Refuse independently recognizable headers anywhere before
        // the first FAT, even beyond the normal backup search window.
        let mut reserved_bytes = vec![0; (f.first - v.sector) as usize];
        v.disk.read_at(v.sector, &mut reserved_bytes)?;
        if reserved_bytes
            .chunks_exact(v.sector as usize)
            .any(|s| crate::disk::filesystem(s).is_some() || &s[..8] == b"EFI PART")
        {
            return Err(invalid("conflicting record in FAT reserved area"));
        }
        let fat32 = f.bits == 32;
        let ext = if fat32 { 64 } else { 36 };
        // Standards-compatible BPB with a non-booting stub. No executable
        // bytes are inferred from an old or unrelated primary sector.
        b[..11].copy_from_slice(b"\xeb\xfe\x90RESCUE  ");
        put16(&mut b, 11, v.sector);
        b[13] = (f.unit / v.sector) as u8;
        put16(&mut b, 14, reserved);
        b[16] = 2;
        put16(&mut b, 17, f.fixed / 32);
        if !fat32 && v.blocks <= u64::from(u16::MAX) {
            put16(&mut b, 19, v.blocks);
        } else {
            put32(&mut b, 32, v.blocks);
        }
        b[21] = f.media;
        let floppy = f.media == 0xf0 && v.blocks == 2880 && v.sector == 512;
        put16(&mut b, 24, if floppy { 18 } else { 63 });
        put16(&mut b, 26, if floppy { 2 } else { 255 });
        put32(&mut b, 28, v.start);
        if fat32 {
            put32(&mut b, 36, f.bytes / v.sector);
            put32(&mut b, 44, f.root);
            put16(&mut b, 48, 0xffff);
            // Only claim conventional reserved sectors supported by
            // surviving FSInfo signatures. Do not create or edit FSInfo.
            if reserved > 1 {
                let mut tmp = vec![0; v.sector as usize];
                v.disk.read_at(v.sector, &mut tmp)?;
                if fsinfo(&tmp) {
                    put16(&mut b, 48, 1);
                    if reserved > 7 {
                        v.disk.read_at(7 * v.sector, &mut tmp)?;
                        if fsinfo(&tmp) {
                            v.disk.read_at(6 * v.sector, &mut tmp)?;
                            if !blank(&tmp) {
                                return Err(invalid(
                                    "FAT32 backup location contains conflicting data",
                                ));
                            }
                            put16(&mut b, 50, 6);
                        }
                    }
                }
            }
        } else {
            put16(&mut b, 22, f.bytes / v.sector);
        }
        b[ext] = if f.media == 0xf0 { 0 } else { 0x80 };
        b[ext + 2] = 0x29;
        b[ext + 7..ext + 18].copy_from_slice(&self.evidence.label.unwrap_or(*b"NO NAME    "));
        b[ext + 18..ext + 26].copy_from_slice(match f.bits {
            12 => b"FAT12   ",
            16 => b"FAT16   ",
            _ => b"FAT32   ",
        });
        b[510..512].copy_from_slice(&[0x55, 0xaa]);
        Ok(b)
    }
}

/// Reconstruct a missing FAT12/16/32 boot record using two matching FATs,
/// the supplied exact volume length and live directory metadata. Rebuilds a
/// data volume, not a boot loader. Writes only a new, verified whole image.
pub fn rebuild_fat(
    image: &Path,
    destination: &Path,
    base: u64,
    length: u64,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<String> {
    rebuild_fat_in(
        &Snapshot::open(image)?,
        destination,
        base,
        length,
        sector,
        cancel,
        None,
    )
}

pub(crate) fn rebuild_fat_in(
    source: &Snapshot,
    destination: &Path,
    base: u64,
    length: u64,
    sector: u32,
    cancel: &Cancel,
    required_bits: Option<u32>,
) -> io::Result<String> {
    let v = Volume::open(source, base, length, sector, cancel)?;
    if v.blocks > u64::from(u32::MAX) || v.start > u64::from(u32::MAX) {
        return Err(invalid("selected volume exceeds FAT boot parameter limits"));
    }
    let mut prefix = vec![0; (v.sector * 2).max(2048) as usize];
    v.disk.read_at(0, &mut prefix)?;
    if &prefix[v.sector as usize..][..8] == b"EFI PART"
        || crate::disk::filesystem(&prefix).is_some()
        || !v.copies()?.is_empty()
    {
        return Err(invalid(
            "found a surviving boot record or conflicting filesystem",
        ));
    }
    let primary = &prefix[..v.sector as usize];
    let (candidate, boot) = if blank(primary) {
        let candidate = Search::infer(&v)?;
        let boot = candidate.sector(&v)?;
        (candidate, boot)
    } else {
        Candidate::signature(&v, primary)?
    };
    let f = candidate.fat;
    if required_bits.is_some_and(|bits| bits != f.bits) {
        return Err(invalid(
            "inferred FAT width disagrees with the MBR partition type",
        ));
    }
    let mut patches = vec![(0, boot.as_slice())];
    if f.bits == 32 && le16(&boot, 50) == 6 {
        patches.push((6 * v.sector, boot.as_slice()));
    }
    v.publish(source, destination, &patches, cancel, |staged| {
        let mut actual = vec![0; boot.len()];
        for &(at, _) in &patches {
            staged.disk.read_at(at, &mut actual)?;
            if actual != boot {
                return Err(io::Error::other(
                    "rebuilt FAT boot sector read-back mismatch",
                ));
            }
        }
        verify(staged, f, &candidate.table)
    })?;
    let backup = if patches.len() == 2 {
        " and backup sector 6"
    } else {
        ""
    };
    Ok(format!(
        "Rebuilt FAT{} primary at byte {base}{backup}, {} bytes/cluster, {} clusters, {} files and {} directories checked. For data recovery only. Do not boot the image.",
        f.bits, f.unit, f.count, candidate.evidence.files, candidate.evidence.dirs
    ))
}
