//! Copy-only equivalent of TestDisk thfs.c. A plausible header by itself
//! is insufficient. Check each donor against separate metadata on disk.
use super::{
    Cancel, Snapshot, View, Volume, bad, be16, be32, be64, check_cancel, filesystem, header_length,
    invalid, unsupported,
};
use crate::boot::Donor;
use std::{
    io::{self, Read, Write},
    path::Path,
};

type Header = [u8; 512];

fn headers(v: &View<'_>) -> io::Result<(Header, Header)> {
    let mut primary = [0; 512];
    let mut alternate = [0; 512];
    v.read_at(1024, &mut primary)?;
    v.read_at(v.len() - 1024, &mut alternate)?;
    Ok((primary, alternate))
}

// The classic master directory block (TestDisk hfs.h) describes the
// allocation area in units of drAlBlkSiz, starting at sector drAlBlSt.
fn classic_length(h: &Header) -> Option<u64> {
    let blocks = be16(h, 18);
    let block = be32(h, 20) as u64;
    let first = be16(h, 28);
    let length = first as u64 * 512 + blocks as u64 * block + 1024;
    (&h[..2] == b"BD"
        && blocks > 0
        && block >= 512
        && block.is_multiple_of(512)
        && first >= 4
        && be16(h, 34) <= blocks
        && h[36] <= 27
        && length <= 2049u64 << 30)
        .then_some(length)
}

fn plausible(h: &Header) -> bool {
    classic_length(h).is_some() || header_length(h, u64::MAX).is_ok()
}

// Both families use the same B-tree node descriptor and initial header
// fields. The catalog needs data records even on an otherwise empty volume.
fn tree_header(h: &[u8], length: u64, catalog: bool) -> io::Result<()> {
    let records = be32(h, 20);
    let first = be32(h, 24);
    let last = be32(h, 28);
    let size = be16(h, 32);
    let total = be32(h, 36);
    if h[8] != 1
        || h[9] != 0
        || be16(h, 10) != 3
        || !(512..=32768).contains(&size)
        || !size.is_power_of_two()
        || first >= total
        || last >= total
        || (first == 0) != (records == 0)
        || (last == 0) != (records == 0)
        || (catalog && records == 0)
        || total as u64 * size as u64 > length
    {
        return Err(bad("HFS header disagrees with B-tree metadata"));
    }
    Ok(())
}

fn classic_metadata(v: &View<'_>, h: &Header) -> io::Result<()> {
    if matches!(&h[124..126], b"H+" | b"HX") {
        return Err(unsupported("select the embedded HFS+ volume directly"));
    }
    let first = be16(h, 28) as u64 * 512;
    let block = be32(h, 20) as u64;
    let blocks = be16(h, 18) as usize;
    let bitmap = be16(h, 14) as u64 * 512;
    let mut map = vec![0; blocks.div_ceil(8)];
    if bitmap < 1536 || bitmap + map.len() as u64 > first {
        return Err(bad("invalid classic HFS bitmap location"));
    }
    v.read_at(bitmap, &mut map)?;
    for pos in [130, 146] {
        let length = be32(h, pos) as u64;
        let mut covered = 0;
        let mut ended = false;
        for e in h[pos + 4..pos + 16].as_chunks::<4>().0 {
            let start = be16(e, 0) as usize;
            let count = be16(e, 2) as usize;
            if start == 0 && count == 0 {
                ended = true;
                continue;
            }
            if ended || count == 0 || start + count > blocks {
                return Err(bad("invalid classic HFS metadata extent"));
            }
            // Consume the allocation bits so overlapping extents also fail.
            for bit in start..start + count {
                let byte = &mut map[bit / 8];
                let mask = 0x80 >> (bit % 8);
                if *byte & mask == 0 {
                    return Err(bad("unallocated or overlapping classic HFS metadata"));
                }
                *byte &= !mask;
            }
            covered += count as u64 * block;
        }
        if length < 512 || length > covered {
            return Err(unsupported(
                "classic HFS needs both trees in their inline extents",
            ));
        }
        let mut tree = [0; 40];
        v.read_at(first + be16(h, pos + 4) as u64 * block, &mut tree)?;
        tree_header(&tree, length, pos == 146)?;
    }
    Ok(())
}

fn verify(v: &View<'_>, h: &Header) -> io::Result<()> {
    let classic = classic_length(h);
    let len = match classic {
        Some(len) => len,
        None => header_length(h, v.len())?,
    };
    if len != v.len() {
        return Err(bad("HFS header length differs from the selected volume"));
    }
    if classic.is_some() {
        return classic_metadata(v, h);
    }
    // Reuse the HFS+ reader's overflow tree, reserved block, fork and
    // allocation bitmap checks, including when only the alternate survives.
    if be64(h, 192) < 512 {
        return Err(bad("missing HFS+ extents tree"));
    }
    let mut volume = Volume::from_header(v.clone(), h)?;
    if be32(h, 4) & (1 << 13) != 0 {
        // A journaled header must at least locate a separate, allocated
        // journal info block. Inspecting or replaying its log is independent.
        let storage = &mut volume.storage;
        let start = be32(h, 12) as u64 * storage.bs;
        let info = start..start + storage.bs;
        if info.end > len
            || storage
                .reserved
                .iter()
                .any(|r| info.start < r.end && r.start < info.end)
            || !storage.bitmap.allocated(v, &info)?
        {
            return Err(bad("invalid HFS+ journal info block"));
        }
    }
    let mut tree = [0; 40];
    volume.catalog.read(v, 0, &mut tree)?;
    tree_header(&tree, volume.catalog.size, true)
}

fn compatible(old: &Header, donor: &Header) -> bool {
    if old == &[0; 512] || old == &[0xff; 512] {
        return true;
    }
    // A nonblank damaged copy must agree on geometry, creation time and
    // Finder volume ID. Never switch formats on a recognizable header.
    if matches!(&old[..2], b"BD" | b"H+" | b"HX") && old[..2] != donor[..2] {
        return false;
    }
    if &donor[..2] == b"BD" {
        old[2..6] == donor[2..6]
            && old[18..24] == donor[18..24]
            && old[28..30] == donor[28..30]
            && old[116..124] == donor[116..124]
    } else {
        old[16..20] == donor[16..20]
            && old[40..48] == donor[40..48]
            && old[104..112] == donor[104..112]
    }
}

// Only called on a bounded view of a proposed placement. A matching pair
// of headers corroborates a primary. Require separate allocation and tree
// evidence to recover a start from a surviving alternate.
// None tells the scanner to skip both interpretations. This is either
// a known matching pair or an inconclusive read within the probe budget.
pub(crate) fn validate_placement(
    v: &View<'_>,
    h: &Header,
    alternate: bool,
) -> io::Result<Option<bool>> {
    let mut other = [0; 512];
    v.read_at(if alternate { 1024 } else { v.len() - 1024 }, &mut other)?;
    if compatible(&other, h) {
        if plausible(&other) {
            return Ok((!alternate).then_some(true));
        }
    } else if alternate {
        return Ok(Some(false));
    }
    match verify(v, h) {
        Ok(()) => Ok(Some(true)),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::Unsupported
            ) =>
        {
            Ok(Some(false))
        }
        Err(e)
            if e.get_ref()
                .is_some_and(|e| e.is::<crate::source::BudgetExceeded>()) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// Restore one damaged HFS, HFS+ or HFSX header on a new whole-image copy.
/// Supply an exact 512-byte-aligned volume range. Exactly one header must
/// be plausible and match the on-disk metadata. Returns the new image SHA-256.
pub fn repair_header(
    image: &Path,
    dest: &Path,
    base: u64,
    length: u64,
    cancel: &Cancel,
) -> io::Result<String> {
    check_cancel(cancel)?;
    repair_header_in(&Snapshot::open(image)?, dest, base, length, cancel, None)
}

pub(crate) fn repair_header_in(
    source: &Snapshot,
    dest: &Path,
    base: u64,
    length: u64,
    cancel: &Cancel,
    required: Option<Donor>,
) -> io::Result<String> {
    if !base.is_multiple_of(512)
        || !length.is_multiple_of(512)
        || length < 3072
        || base.checked_add(length).is_none_or(|end| end > source.size)
    {
        return Err(invalid("expected an aligned, in-bounds HFS volume"));
    }
    let v = View::new(&source.file, base, length, cancel)?;
    let (main, alternate) = headers(&v)?;
    let (donor, old, target) = match (plausible(&main), plausible(&alternate)) {
        (true, false) => (main, alternate, base + length - 1024),
        (false, true) => (alternate, main, base + 1024),
        (true, true) => {
            return Err(invalid(
                "both HFS headers are plausible, refusing to choose",
            ));
        }
        (false, false) => return Err(invalid("neither HFS header is usable")),
    };
    if required.is_some_and(|side| (side == Donor::Backup) != (target == base + 1024)) {
        return Err(invalid(
            "the requested HFS repair direction is unsupported by the surviving header",
        ));
    }
    if !compatible(&old, &donor) {
        return Err(invalid(
            "damaged HFS header has conflicting volume evidence",
        ));
    }
    verify(&v, &donor)?;
    source.check()?;

    // Hash exactly the byte stream written, including unrelated partitions.
    let mut tmp = filesystem::stage(dest)?;
    let before = View::new(&source.file, 0, target, cancel)?;
    let after = View::new(
        &source.file,
        target + 512,
        source.size - target - 512,
        cancel,
    )?;
    let (hash, n) = crate::output::copy_hash(before.chain(&donor[..]).chain(after), &mut tmp)?;
    tmp.flush()?;
    let staged = View::new(tmp.as_file(), base, length, cancel)?;
    if n != source.size
        || tmp.as_file().metadata()?.len() != source.size
        || headers(&staged)? != (donor, donor)
    {
        return Err(bad("repaired HFS headers failed read-back validation"));
    }
    verify(&staged, &donor)?;
    filesystem::publish(tmp, dest, source, cancel)?;
    Ok(hash)
}
