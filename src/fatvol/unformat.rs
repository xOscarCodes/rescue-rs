//! Recover files from surviving FAT subdirectory clusters after a quick
//! format. Missing chains force a contiguous estimate, even for live-looking
//! entries. See docs/fat-unformat.md for the evidence and limitations.
use super::{
    Cancel, Digest, Format, Path, Run, Serialize, Sha256, Slots, Snapshot, View, Volume, Write,
    entries::fat_cluster, filesystem, invalid, io, u16_at, u32_at,
};
use std::ops::Range;

mod batch;
pub(crate) use batch::run_in;

/// One nonempty file whose entire estimated run fits inside the search area.
/// Positions are absolute image bytes. The path is a display hint only.
#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    /// Address of the short directory record, also used for recovery.
    pub id: u64,
    pub path: String,
    pub size: u64,
    /// Beginning of the file's first cluster.
    pub offset: u64,
    /// Inferred historical allocation unit in bytes.
    pub cluster_size: u64,
    /// Always true. Missing allocation chains cannot establish contiguity.
    pub estimated: bool,
}

const MAX_RUNS: usize = 1_048_576;
const MAX_DIRS: usize = 65_536;
const MAX_FILES: usize = 262_144;

struct Area(Vec<Range<u64>>);

impl Area {
    // A quick format may have written a new FAT and new files. Only accept
    // old directories and data wholly inside a single current free run.
    fn new(v: &View<'_>, sector: u64, require_map: bool) -> io::Result<Self> {
        let mut prefix = vec![0; (sector * 2).max(2048) as usize];
        v.read_at(0, &mut prefix)?;
        if matches!(
            &prefix[3..11],
            b"EXFAT   " | b"-FVE-FS-" | b"NTFS    " | b"ReFS    "
        ) || &prefix[sector as usize..][..8] == b"EFI PART"
            || matches!(&prefix[1024..1028], b"H+\0\x04" | b"HX\0\x05")
        {
            return Err(invalid("expected a classic FAT volume"));
        }
        let mut runs = Vec::new();
        match crate::disk::filesystem(&prefix) {
            Some(("FAT12" | "FAT16" | "FAT32", length))
                if length == v.len() && u16_at(&prefix, 11) == sector =>
            {
                let mut current = Volume::open(v.clone())?;
                current.free_ranges(0, |at, len| {
                    if !at.is_multiple_of(sector) || !len.is_multiple_of(sector) {
                        return Err(invalid("unaligned FAT free runs"));
                    }
                    if runs.len() >= MAX_RUNS {
                        return Err(invalid("too many free runs for FAT unformat"));
                    }
                    runs.push(at..at + len);
                    Ok(())
                })?;
            }
            None if prefix[510..512] != [0x55, 0xaa] => {
                // A damaged signature alone does not make allocated space
                // free. Have the caller restore the BPB before scanning.
                if matches!(u16_at(&prefix, 11), 512 | 1024 | 2048 | 4096)
                    && prefix[13].is_power_of_two()
                    && u16_at(&prefix, 14) > 0
                    && matches!(prefix[16], 1 | 2)
                {
                    return Err(invalid(
                        "damaged FAT boot signature, recover the boot record first",
                    ));
                }
                if require_map {
                    return Err(invalid("free-space unformat requires a current FAT"));
                }
                runs.push(sector..v.len());
            }
            _ => return Err(invalid("conflicting volume or mismatched FAT range")),
        }
        Ok(Self(runs))
    }

    fn contains(&self, start: u64, end: u64) -> bool {
        let n = self.0.partition_point(|r| r.end <= start);
        self.0
            .get(n)
            .is_some_and(|r| r.start <= start && end <= r.end)
    }

    fn files(
        &self,
        v: &View<'_>,
        base: u64,
        sector: u64,
        mut progress: impl FnMut(u64),
    ) -> io::Result<Vec<Entry>> {
        let mut dirs = Vec::new();
        let mut buf = vec![0; 1 << 20];
        for run in &self.0 {
            let mut at = run.start;
            while at < run.end {
                let size = (run.end - at).min(buf.len() as u64) as usize;
                v.read_at(at, &mut buf[..size])?;
                for b in buf[..size].chunks_exact(sector as usize) {
                    if let Some(dir) = Directory::read(b, at) {
                        if dirs.len() >= MAX_DIRS {
                            return Err(invalid("too many orphan FAT directory candidates"));
                        }
                        dirs.push(dir);
                    }
                    at += sector;
                }
                progress(at);
            }
        }
        let geometry = Geometry::infer(v, sector, self, &dirs)?;
        geometry.files(v, base, self, &dirs)
    }
}

#[derive(Clone, Copy)]
struct Directory {
    at: u64,
    cluster: u64,
    parent: u64,
}

impl Directory {
    fn read(b: &[u8], at: u64) -> Option<Self> {
        if &b[..11] != b".          "
            || &b[32..43] != b"..         "
            || b[11] != 0x10
            || b[43] != 0x10
            || u32_at(b, 28) != 0
            || u32_at(b, 60) != 0
            || (b[21] | b[53]) & 0xf0 != 0
        {
            return None;
        }
        let cluster = fat_cluster(b, Format::Fat32);
        let parent = fat_cluster(&b[32..], Format::Fat32);
        (cluster >= 2 && parent != 1 && parent != cluster).then_some(Self {
            at,
            cluster,
            parent,
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Geometry {
    heap: u64,
    unit: u64,
    limit: u64,
    kind: Format,
}

impl Geometry {
    // Each '.' entry independently implies a heap origin for each legal
    // power-of-two cluster size. Two distinct clusters must imply the same
    // origin. Sorting offsets avoids comparing every pair of directories.
    fn infer(v: &View<'_>, sector: u64, area: &Area, dirs: &[Directory]) -> io::Result<Self> {
        let mut found = None;
        let mut starts = Vec::with_capacity(dirs.len());
        for shift in 0..=7 {
            if v.cancelled() {
                return Err(io::Error::other("cancelled"));
            }
            let unit = sector << shift;
            starts.clear();
            for dir in dirs {
                let Some(start) = dir.at.checked_sub((dir.cluster - 2) * unit) else {
                    continue;
                };
                if !area.contains(dir.at, dir.at + unit) {
                    continue;
                }
                let count = (v.len() - start) / unit;
                let (bits, reserved) = match count {
                    0..4085 => (12, 0xff0),
                    4085..65525 => (16, 0xfff0),
                    65525..=0x0fff_fff5 => (32, 0x0fff_fff0),
                    _ => continue,
                };
                if start >= sector + ((count + 2) * bits).div_ceil(8)
                    && dir.cluster.max(dir.parent) < reserved.min(count + 2)
                {
                    starts.push(start);
                }
            }
            starts.sort_unstable();
            for pair in starts.windows(2) {
                if pair[0] != pair[1] {
                    continue;
                }
                let heap = pair[0];
                let count = (v.len() - heap) / unit;
                let (kind, reserved) = match count {
                    0..4085 => (Format::Fat12, 0xff0),
                    4085..65525 => (Format::Fat16, 0xfff0),
                    _ => (Format::Fat32, 0x0fff_fff0),
                };
                let geometry = Self {
                    heap,
                    unit,
                    kind,
                    limit: (count + 2).min(reserved),
                };
                if found.is_some_and(|old| old != geometry) {
                    return Err(invalid(
                        "multiple FAT cluster layouts match the surviving directories",
                    ));
                }
                found = Some(geometry);
            }
        }
        found.ok_or_else(|| {
            invalid("need two surviving FAT directories at distinct cluster numbers")
        })
    }

    fn start(self, n: u64) -> u64 {
        self.heap + (n - 2) * self.unit
    }

    fn files(
        self,
        v: &View<'_>,
        base: u64,
        area: &Area,
        dirs: &[Directory],
    ) -> io::Result<Vec<Entry>> {
        let mut files = Vec::new();
        let mut occupied = Vec::new();
        let mut budget = 256u64 << 20;
        let mut names = 64usize << 20;
        for dir in dirs {
            if dir.cluster.max(dir.parent) >= self.limit
                || self.start(dir.cluster) != dir.at
                || !area.contains(dir.at, dir.at + self.unit)
            {
                continue;
            }
            budget = budget
                .checked_sub(self.unit)
                .ok_or_else(|| invalid("FAT directory scan limit exceeded"))?;
            occupied.push(dir.at);
            if dir.parent != 0 {
                occupied.push(self.start(dir.parent));
            }
            // Without the historical links only the first directory
            // cluster is grounded in evidence.
            let mut slots = Slots::new(vec![Run {
                at: dir.at,
                len: self.unit,
            }]);
            while let Some(r) = slots.record(v, self.kind)? {
                if r.deleted || !(2..self.limit).contains(&r.first) {
                    continue;
                }
                let at = self.start(r.first);
                if r.directory {
                    if occupied.len() >= 1_048_576 {
                        return Err(invalid("too many FAT subdirectory references"));
                    }
                    occupied.push(at);
                    continue;
                }
                let units = r.size.div_ceil(self.unit);
                if units == 0 || r.first + units > self.limit {
                    continue;
                }
                if files.len() >= MAX_FILES {
                    return Err(invalid("too many FAT unformat candidates"));
                }
                let path = format!("/inode_{}/{}", dir.cluster, r.name);
                names = names
                    .checked_sub(path.len())
                    .ok_or_else(|| invalid("FAT name budget exceeded"))?;
                files.push(Entry {
                    id: base + r.at,
                    offset: base + at,
                    path,
                    size: r.size,
                    cluster_size: self.unit,
                    estimated: true,
                });
            }
        }
        occupied.sort_unstable();
        files.sort_unstable_by_key(|e| e.offset);
        // Drop every side of an overlap, including a shorter file nested
        // inside an earlier one. Also exclude directory clusters.
        let mut previous_end = 0;
        let mut safe = Vec::new();
        let mut iter = files.into_iter().peekable();
        while let Some(e) = iter.next() {
            if v.cancelled() {
                return Err(io::Error::other("cancelled"));
            }
            let at = e.offset - base;
            let end = at + e.size.div_ceil(self.unit) * self.unit;
            let i = occupied.partition_point(|&n| n < at);
            let j = dirs.partition_point(|d| d.at < at);
            // A record straddling a free-space or saved-range boundary
            // can still conflict with a second record inside the range.
            if at >= previous_end
                && area.contains(at, end)
                && dirs.get(j).is_none_or(|d| d.at >= end)
                && iter.peek().is_none_or(|next| next.offset - base >= end)
                && occupied.get(i).is_none_or(|&n| n >= end)
            {
                safe.push(e);
            }
            previous_end = previous_end.max(end);
        }
        Ok(safe)
    }
}

fn volume<'a>(
    s: &'a Snapshot,
    base: u64,
    length: u64,
    sector: u64,
    cancel: &'a Cancel,
) -> io::Result<View<'a>> {
    if !matches!(sector, 512 | 1024 | 2048 | 4096)
        || !base.is_multiple_of(sector)
        || !length.is_multiple_of(sector)
        || !(24..=u64::from(u32::MAX)).contains(&(length / sector))
        || base.checked_add(length).is_none_or(|end| end > s.size)
    {
        return Err(invalid(
            "expected aligned, in-bounds FAT volume of at least 24 logical sectors",
        ));
    }
    View::new(&s.file, base, length, cancel)
}

fn find(
    s: &Snapshot,
    base: u64,
    length: u64,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<Vec<Entry>> {
    let sector = u64::from(sector);
    let v = volume(s, base, length, sector, cancel)?;
    let files = Area::new(&v, sector, false)?.files(&v, base, sector, |_| {})?;
    s.check()?;
    if cancel.cancelled() {
        return Err(io::Error::other("cancelled"));
    }
    Ok(files)
}

/// Scan an exact volume range in bytes for surviving directory clusters.
/// All returned files are contiguous estimates. Keep the image unchanged.
pub fn list(
    image: &Path,
    base: u64,
    length: u64,
    sector: u32,
    cancel: &Cancel,
    mut visit: impl FnMut(Entry),
) -> io::Result<()> {
    let source = Snapshot::open(image)?;
    for entry in find(&source, base, length, sector, cancel)? {
        if cancel.cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        visit(entry);
    }
    if cancel.cancelled() {
        return Err(io::Error::other("cancelled"));
    }
    source.check()
}

/// Recompute the estimate at the given absolute entry ID. Export exactly
/// the stated size to a new path and return the lowercase SHA-256 digest.
/// The digest identifies the output, not the original file's integrity.
pub fn recover(
    image: &Path,
    base: u64,
    length: u64,
    sector: u32,
    id: u64,
    destination: &Path,
    cancel: &Cancel,
) -> io::Result<String> {
    let source = Snapshot::open(image)?;
    let e = find(&source, base, length, sector, cancel)?
        .into_iter()
        .find(|entry| entry.id == id)
        .ok_or_else(|| invalid("no eligible FAT unformat file at the requested ID"))?;
    let data = View::new(&source.file, e.offset, e.size, cancel)?;
    let mut tmp = filesystem::stage(destination)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0; 128 << 10];
    let mut pos = 0;
    while pos < e.size {
        let n = (e.size - pos).min(buf.len() as u64) as usize;
        data.read_at(pos, &mut buf[..n])?;
        tmp.write_all(&buf[..n])?;
        hash.update(&buf[..n]);
        pos += n as u64;
    }
    filesystem::publish(tmp, destination, &source, cancel)?;
    Ok(format!("{:x}", hash.finalize()))
}

/// Run only the FAT directory pass of PhotoRec's `search,status=unformat`.
/// Select an exact volume with [crate::Options::offset] and [crate::Options::length].
/// Carving signatures and alignment do not filter directory records. A surviving
/// FAT always restricts recovery to free clusters. Setting `unallocated` requires
/// that map to exist. Every finding has [crate::Integrity::Estimated].
///
/// Use `None` for a dry run, or a fresh directory in a trusted parent for
/// recovery. All three size and count quotas apply before publication. Use
/// [crate::verify] to check copied bytes and completion, and [list] to look up
/// historical name hints by absolute data offset.
pub fn run(
    image: &Path,
    output: Option<&Path>,
    opts: &crate::Options,
    sector: u32,
    cancel: &Cancel,
    event: impl FnMut(crate::Event),
) -> io::Result<crate::Stats> {
    run_in(
        Snapshot::open(image)?,
        output,
        opts,
        sector,
        None,
        cancel,
        event,
    )
}
