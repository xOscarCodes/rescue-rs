//! Explicit expert operation corresponding to TestDisk's FAT_init_rootdir.
//! Never invoked by boot reconstruction, mirror repair or directory listing.
use super::{Cancel, Fat, Path, Snapshot, Volume, invalid, io, le32, verify_tables};

struct Allocation {
    chains: u64,
    clusters: u64,
}

// A missing directory cannot establish ownership. Check the chain graph
// itself without treating orphans as free space or assigning them names.
fn allocations(fat: Fat, table: &[u8]) -> io::Result<Allocation> {
    let bad = fat.mask() - 8;
    let mut incoming = vec![false; fat.count as usize + 2];
    let mut clusters = 0;
    for n in 2..fat.count + 2 {
        let next = fat.entry(table, n);
        if next == 0 || next == bad {
            continue;
        }
        if !fat.cluster(n) {
            return Err(invalid("allocated cluster in the reserved FAT range"));
        }
        clusters += 1;
        if !fat.eoc(next)
            && (!fat.cluster(next) || std::mem::replace(&mut incoming[next as usize], true))
        {
            return Err(invalid("invalid or cross-linked FAT chain"));
        }
    }
    // With in-degree at most one, a walk from a head cannot enter a
    // cycle. Any unvisited allocated clusters belong to isolated cycles.
    let mut visited = 0;
    let mut chains = 0;
    for n in 2..fat.count + 2 {
        if incoming[n as usize] {
            continue;
        }
        let mut next = fat.entry(table, n);
        if next == 0 || next == bad {
            continue;
        }
        chains += 1;
        visited += 1;
        while !fat.eoc(next) {
            if !fat.cluster(next) || visited >= clusters {
                return Err(invalid("FAT chain ends in a free or bad cluster"));
            }
            next = fat.entry(table, next);
            visited += 1;
        }
    }
    if visited != clusters {
        return Err(invalid("cyclic FAT chain"));
    }
    Ok(Allocation { chains, clusters })
}

fn erased_root(root: &[u8], sector: usize) -> io::Result<()> {
    // A zero initial byte already terminates a usable empty directory.
    // Even after an end marker, do not clear stale or deleted records.
    if root[0] == 0 {
        return Err(invalid("FAT root already has an empty-directory marker"));
    }
    for block in root.chunks_exact(sector) {
        let fill = block[0];
        // For a nonzero uniform fill require invalid reserved attribute
        // bits in every slot. E5 is a deletion marker and must survive.
        if (fill != 0 && (fill == 0xe5 || fill & 0xc0 == 0)) || !block.iter().all(|&b| b == fill) {
            return Err(invalid(
                "root may contain surviving FAT records, refusing initialization",
            ));
        }
    }
    Ok(())
}

/// Initialize an unusable FAT12/16 fixed root to zeroes in a new raw copy.
/// Requires exact volume bounds, an intact boot sector, two identical FATs
/// and only invalid uniform fills or zeroes throughout the root area.
/// Leaves allocation chains intact but unnamed. Cannot recover files.
pub fn init_fat_root(
    image: &Path,
    destination: &Path,
    base: u64,
    length: u64,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<String> {
    init_fat_root_in(
        &Snapshot::open(image)?,
        destination,
        base,
        length,
        sector,
        cancel,
    )
}

pub(crate) fn init_fat_root_in(
    source: &Snapshot,
    destination: &Path,
    base: u64,
    length: u64,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<String> {
    let v = Volume::open(source, base, length, sector, cancel)?;
    let mut boot = vec![0; sector as usize];
    v.disk.read_at(0, &mut boot)?;
    let fat = Fat::parse(&v, &boot)?;
    if fat.fixed == 0 {
        return Err(invalid("only FAT12 and FAT16 have a fixed root directory"));
    }
    let mut next = [0; 8];
    v.disk.read_at(v.sector, &mut next)?;
    let partition_table = boot[446..510].as_chunks::<16>().0.iter().any(|entry| {
        matches!(entry[0], 0 | 0x80) && entry[4] != 0 && le32(entry, 8) != 0 && le32(entry, 12) != 0
    });
    if &next == b"EFI PART" || partition_table || !v.copies()?.is_empty() {
        return Err(invalid("conflicting partition table or boot record"));
    }
    let need = ((fat.count + 2) * u64::from(fat.bits)).div_ceil(8);
    if fat.bytes - need > fat.unit + v.sector {
        return Err(invalid("unexpectedly large FAT for the selected volume"));
    }
    let [table, mirror] = fat.tables(&v)?;
    if !fat.header(&table) || table != mirror || table.iter().all(|&b| b == 0xff) {
        return Err(invalid(
            "expected two identical FATs with valid reserved entries",
        ));
    }
    let Allocation { chains, clusters } = allocations(fat, &table)?;
    let at = fat.heap() - fat.fixed;
    let mut root = vec![0; fat.fixed as usize];
    v.disk.read_at(at, &mut root)?;
    erased_root(&root, sector as usize)?;

    root.fill(0);
    v.publish(source, destination, &[(at, &root)], cancel, |staged| {
        verify_tables(staged, fat, &table)?;
        let mut actual = vec![0; boot.len()];
        staged.disk.read_at(0, &mut actual)?;
        if actual != boot {
            return Err(io::Error::other(
                "FAT boot sector changed during root initialization",
            ));
        }
        actual.resize(root.len(), 0);
        staged.disk.read_at(at, &mut actual)?;
        if actual != root {
            return Err(io::Error::other("FAT root read-back mismatch"));
        }
        Ok(())
    })?;
    Ok(format!(
        "Initialized an empty FAT{} root at bytes {}..{} (exclusive end) in the copy. Retained {chains} orphan chain{} across {clusters} allocated cluster{}. No filenames or directory links recovered.",
        fat.bits,
        base + at,
        base + fat.heap(),
        if chains == 1 { "" } else { "s" },
        if clusters == 1 { "" } else { "s" }
    ))
}
