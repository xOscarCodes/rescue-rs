//! Read-only superblock discovery and block-group selection. These operations
//! need superblock geometry only. They do not depend on intact descriptors.
use super::{
    Cancel, Serialize, Snapshot, View, bad, filesystem, invalid, le16, le32, unsupported,
    volume::{BIT64, METADATA_CSUM, crc32c, has_superblock},
};
use std::{collections::BTreeSet, io, path::Path};

const PRIMARY: u64 = 1024;
const MAX_TARGETS: usize = 262_144;
type Raw = [u8; 1024];

/// One observed primary or backup superblock. A valid copy may still be stale.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Superblock {
    /// Absolute byte address of the 1024-byte record.
    pub offset: u64,
    /// Containing block, relative to the volume.
    pub block: u64,
    pub group: u64,
    pub block_size: u64,
    pub volume_size: u64,
    pub filesystem: String,
    pub uuid: String,
    pub label: String,
    /// False for layouts without a superblock checksum.
    pub checksum_verified: bool,
    pub primary: bool,
}

/// One maximal run of adjacent selected block groups, in absolute bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TargetRange {
    pub offset: u64,
    pub length: u64,
    pub first_group: u64,
    pub last_group: u64,
    pub block_size: u64,
}

#[derive(PartialEq, Eq)]
struct Geometry {
    bs: u64,
    blocks: u64,
    first: u64,
    bpg: u64,
    ipg: u64,
    inodes: u64,
    count: u64,
    uuid: [u8; 16],
    checksum: bool,
    sparse: bool,
    sparse2: Option<[u64; 2]>,
}

impl Geometry {
    // Validate each copy independently, including its physical position.
    // Never use a backup's 16-bit group field alone to compute the volume base.
    fn parse(sb: &Raw, at: u64, limit: u64) -> Option<Self> {
        let rev = le32(sb, 76);
        let log = le32(sb, 24);
        if le16(sb, 56) != 0xef53 || rev > 1 || log > 6 || le16(sb, 60) > 3 {
            return None;
        }
        let bs = 1024u64 << log;
        let wide = le32(sb, 96) & BIT64 != 0;
        let wide_field = |low, high| le32(sb, low) | if wide { le32(sb, high) << 32 } else { 0 };
        let blocks = wide_field(4, 336);
        let first = le32(sb, 20);
        let bpg = le32(sb, 32);
        let ipg = le32(sb, 40);
        let inodes = le32(sb, 0);
        let inode_size = if rev == 0 { 128 } else { le16(sb, 88) };
        let bigalloc = le32(sb, 100) & 0x200 != 0;
        let cluster_log = le32(sb, 28);
        if blocks <= first
            || blocks > limit / bs
            || wide_field(12, 344) > blocks
            || le32(sb, 16) > inodes
            || first != u64::from(bs == 1024 && !bigalloc)
            || !(8..=bs * 8).contains(&ipg)
            || !ipg.is_multiple_of(8)
            || !(128..=bs).contains(&inode_size)
            || !inode_size.is_power_of_two()
            || !bpg.is_multiple_of(8)
            || bpg == 0
            || (wide && le16(sb, 254) != 64)
        {
            return None;
        }
        if bigalloc {
            let clusters = le32(sb, 36);
            if !(log..=log + 15).contains(&cluster_log)
                || !(1..=bs * 8).contains(&clusters)
                || bpg != clusters << (cluster_log - log)
            {
                return None;
            }
        } else if bpg > bs * 8 || cluster_log != log {
            return None;
        }
        let count = (blocks - first).div_ceil(bpg);
        if inodes < 11 || inodes.div_ceil(ipg) != count {
            return None;
        }
        let group = if at == PRIMARY {
            0
        } else {
            let relative = (at / bs).checked_sub(first)?;
            if !at.is_multiple_of(bs) || relative == 0 || !relative.is_multiple_of(bpg) {
                return None;
            }
            relative / bpg
        };
        if group >= count || le16(sb, 90) != group.min(0xffff) || !has_superblock(sb, group) {
            return None;
        }
        let checksum = le32(sb, 100) & METADATA_CSUM != 0;
        if !checksum_valid(sb) {
            return None;
        }
        Some(Self {
            bs,
            blocks,
            first,
            bpg,
            ipg,
            inodes,
            count,
            checksum,
            uuid: sb[104..120].try_into().unwrap(),
            sparse: le32(sb, 100) & 1 != 0,
            sparse2: (le32(sb, 92) & 0x200 != 0).then(|| [le32(sb, 588), le32(sb, 592)]),
        })
    }

    fn start(&self, group: u64) -> u64 {
        self.first + group * self.bpg
    }

    fn copies(&self) -> io::Result<BTreeSet<u64>> {
        let mut groups = BTreeSet::from([0]);
        if let Some(special) = self.sparse2 {
            groups.extend(special.into_iter().filter(|&g| g < self.count));
        } else if self.sparse {
            for base in [3, 5, 7] {
                let mut g = 1;
                while g < self.count {
                    groups.insert(g);
                    g *= base;
                }
            }
        } else {
            if self.count > MAX_TARGETS as u64 {
                return Err(unsupported("too many dense ext superblock copies"));
            }
            groups.extend(1..self.count);
        }
        Ok(groups)
    }

    fn describe(&self, sb: &Raw, base: u64, at: u64, group: u64) -> Superblock {
        let fs = if le32(sb, 96) & 0x3ffc0 != 0 || le32(sb, 100) & 0xfff8 != 0 {
            "ext4"
        } else if le32(sb, 92) & 4 != 0 {
            "ext3"
        } else {
            "ext2"
        };
        let bytes = &sb[120..136];
        let name = &bytes[..bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len())];
        let label = String::from_utf8_lossy(name)
            .chars()
            .map(|ch| {
                if filesystem::unsafe_label_char(ch) {
                    '�'
                } else {
                    ch
                }
            })
            .collect();
        let raw = format!("{:032x}", u128::from_be_bytes(self.uuid));
        let uuid = format!(
            "{}-{}-{}-{}-{}",
            &raw[..8],
            &raw[8..12],
            &raw[12..16],
            &raw[16..20],
            &raw[20..]
        );
        Superblock {
            offset: base + at,
            block: at / self.bs,
            group,
            block_size: self.bs,
            volume_size: self.blocks * self.bs,
            filesystem: fs.into(),
            uuid,
            label,
            checksum_verified: self.checksum,
            primary: group == 0,
        }
    }
}

// Do not let a corrupt but recognizable primary mask a good backup.
pub(crate) fn checksum_valid(sb: &[u8]) -> bool {
    sb.len() >= 1024
        && (le32(sb, 100) & METADATA_CSUM == 0
            || sb[373] == 1 && u64::from(crc32c(!0, &sb[..1020])) == le32(sb, 1020))
}

// Inspect the group-local record already in the disk scan window. Reconstruct
// the base from the recorded group, then validate the actual position against
// the full layout including the sparse-copy policy and any checksum. Group
// 65535 is ambiguous on volumes with a saturated 16-bit group-number field.
pub(crate) fn backup_superblock(
    bytes: &[u8],
    pos: u64,
    disk_size: u64,
) -> Option<(u64, Superblock)> {
    let sb: &Raw = bytes.get(..1024)?.try_into().ok()?;
    if le16(sb, 56) != 0xef53 {
        return None;
    }
    let group = le16(sb, 90);
    let log = le32(sb, 24);
    if !(1..0xffff).contains(&group) || log > 6 {
        return None;
    }
    let block = le32(sb, 20) + group * le32(sb, 32);
    let delta = block.checked_mul(1024 << log)?;
    let base = pos.checked_sub(delta)?;
    let layout = Geometry::parse(sb, delta, disk_size.checked_sub(base)?)?;
    Some((base, layout.describe(sb, base, delta, group)))
}

fn checked_view<'a>(
    s: &'a Snapshot,
    base: u64,
    length: Option<u64>,
    cancel: &'a Cancel,
) -> io::Result<View<'a>> {
    let available = s
        .size
        .checked_sub(base)
        .ok_or_else(|| invalid("ext volume starts outside image"))?;
    let len = length.unwrap_or(available);
    if len > available || len < 2048 {
        return Err(invalid("invalid ext search window"));
    }
    View::new(&s.file, base, len, cancel)
}

fn read(v: &View<'_>, at: u64) -> io::Result<Raw> {
    let mut sb = [0; 1024];
    v.read_at(at, &mut sb)?;
    Ok(sb)
}

// Validate a single TestDisk candidate independently of the primary copy.
// The on-disk group number saturates on very large volumes.
pub(crate) fn superblock_at(v: &View<'_>, base: u64, at: u64) -> io::Result<Option<Superblock>> {
    let sb = read(v, at)?;
    if le16(&sb, 58) & !3 != 0 {
        return Ok(None);
    }
    Ok(Geometry::parse(&sb, at, v.len()).map(|layout| {
        let group = if at == PRIMARY {
            0
        } else {
            (at / layout.bs - layout.first) / layout.bpg
        };
        layout.describe(&sb, base, at, group)
    }))
}

// A missing primary gives us no block size, group size or sparse layout.
// Probe common first and later sparse copies before resorting to a linear
// search for custom group sizes and nonstandard sparse_super2 locations.
fn find_layout(v: &View<'_>) -> io::Result<Option<Geometry>> {
    let primary = read(v, PRIMARY)?;
    if let Some(layout) = Geometry::parse(&primary, PRIMARY, v.len()) {
        return Ok(Some(layout));
    }
    let mut probes = BTreeSet::new();
    for log in 0..=6 {
        let bs = 1024u64 << log;
        let first = u64::from(log == 0);
        let last = ((v.len() - 1024) / bs).saturating_sub(first) / (bs * 8);
        for factor in [3, 5, 7] {
            let mut group = 1;
            while group <= last {
                probes.insert((first + group * bs * 8) * bs);
                group *= factor;
            }
        }
    }
    for pos in probes {
        if let Some(layout) = Geometry::parse(&read(v, pos)?, pos, v.len()) {
            return Ok(Some(layout));
        }
    }
    let mut buf = vec![0; 1 << 20];
    let mut pos = 2048;
    while pos <= v.len() - 1024 {
        let n = (v.len() - pos).min(buf.len() as u64) as usize;
        v.read_at(pos, &mut buf[..n])?;
        for (i, sb) in buf[..n].as_chunks::<1024>().0.iter().enumerate() {
            if let Some(layout) = Geometry::parse(sb, pos + i as u64 * 1024, v.len()) {
                return Ok(Some(layout));
            }
        }
        pos += n as u64;
    }
    Ok(None)
}

/// Discover matching primary and backup superblocks inside a volume window.
/// A missing primary can require reading the entire window. No writes or replay.
pub fn superblocks(
    image: &Path,
    base: u64,
    length: Option<u64>,
    cancel: &Cancel,
) -> io::Result<Vec<Superblock>> {
    let snapshot = Snapshot::open(image)?;
    let view = checked_view(&snapshot, base, length, cancel)?;
    let mut result = vec![];
    if let Some(layout) = find_layout(&view)? {
        for group in layout.copies()? {
            let pos = if group == 0 {
                PRIMARY
            } else {
                layout.start(group) * layout.bs
            };
            let sb = read(&view, pos)?;
            if Geometry::parse(&sb, pos, view.len()).as_ref() == Some(&layout) {
                result.push(layout.describe(&sb, base, pos, group));
            }
        }
    }
    if cancel.cancelled() {
        return Err(io::Error::other("cancelled"));
    }
    snapshot.check()?;
    Ok(result)
}

pub(crate) fn target_ranges_in(
    snapshot: &Snapshot,
    base: u64,
    volume_length: Option<u64>,
    groups: &[u64],
    inodes: &[u64],
    cancel: &Cancel,
) -> io::Result<Vec<TargetRange>> {
    if groups.is_empty() && inodes.is_empty() {
        return Err(invalid("specify at least one ext group or inode"));
    }
    if groups.len().saturating_add(inodes.len()) > MAX_TARGETS {
        return Err(unsupported("too many ext group and inode targets"));
    }
    let view = checked_view(snapshot, base, volume_length, cancel)?;
    let sb = read(&view, PRIMARY)?;
    let layout = Geometry::parse(&sb, PRIMARY, view.len())
        .ok_or_else(|| bad("invalid ext primary superblock or checksum"))?;
    let mut chosen = BTreeSet::new();
    for &group in groups {
        if group >= layout.count {
            return Err(invalid("ext block group outside volume"));
        }
        chosen.insert(group);
    }
    for &inode in inodes {
        if inode == 0 || inode > layout.inodes {
            return Err(invalid("ext inode outside volume"));
        }
        chosen.insert((inode - 1) / layout.ipg);
    }
    let mut ranges: Vec<TargetRange> = vec![];
    for group in chosen {
        let offset = base + layout.start(group) * layout.bs;
        let end = base + layout.start(group + 1).min(layout.blocks) * layout.bs;
        if let Some(last) = ranges.last_mut()
            && last.last_group + 1 == group
        {
            last.last_group = group;
            last.length = end - last.offset;
        } else {
            ranges.push(TargetRange {
                offset,
                length: end - offset,
                first_group: group,
                last_group: group,
                block_size: layout.bs,
            });
        }
    }
    if cancel.cancelled() {
        return Err(io::Error::other("cancelled"));
    }
    snapshot.check()?;
    Ok(ranges)
}
