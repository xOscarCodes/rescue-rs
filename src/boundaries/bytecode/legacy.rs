use super::{Error, Result, View, require};
use std::io::{BufRead, BufReader, Read};

fn read<const N: usize>(v: &View<'_>, pos: u64) -> Result<[u8; N]> {
    let mut data = [0; N];
    v.read_at(pos, &mut data)?;
    Ok(data)
}

// Palm resource databases give start offsets but no length for the last
// resource. Only promote final types with a known string terminator.
pub(super) fn palm(v: &View<'_>) -> Result<u64> {
    let header = read::<78>(v, 0)?;
    require(&header[60..64] == b"appl" && header[33] & 1 != 0 && header[72..76] == [0; 4])?;
    let count = u16::from_be_bytes([header[76], header[77]]) as u64;
    require((1..=8192).contains(&count))?;
    let base = 78 + 10 * count;
    let mut last = base - 1;
    let mut kind = [0; 4];
    for i in 0..count {
        let rec = read::<10>(v, 78 + 10 * i)?;
        let offset = u32::from_be_bytes(rec[6..10].try_into().unwrap()) as u64;
        require(offset > last)?;
        last = offset;
        kind.copy_from_slice(&rec[..4]);
    }
    require(matches!(&kind, b"tSTR" | b"tAIN" | b"tver"))?;
    let mut input = BufReader::new(v.suffix(last)?.take(65536));
    let n = input.skip_until(0)? as u64;
    require(n > 0 && read::<1>(v, last + n - 1)? == [0])?;
    Ok(last + n)
}

fn word(b: &[u8]) -> u64 {
    u16::from_le_bytes([b[0], b[1]]).into()
}

// Windows 16-bit New Executable. Segments and resources have independent
// alignment shifts. Only stored, non-iterated segments are supported.
pub(super) fn windows(v: &View<'_>) -> Result<u64> {
    let dos = read::<64>(v, 0)?;
    let ne = u32::from_le_bytes(dos[60..64].try_into().unwrap()) as u64;
    require(&dos[..2] == b"MZ" && (64..=1 << 20).contains(&ne))?;
    let h = read::<64>(v, ne)?;
    require(&h[..2] == b"NE" && h[54] == 2)?;
    let count = word(&h[28..]);
    let segments = ne + word(&h[34..]);
    let resources = ne + word(&h[36..]);
    let names = ne + word(&h[38..]);
    let modules = ne + word(&h[40..]);
    let imports = ne + word(&h[42..]);
    let entries = ne + word(&h[4..]);
    let shift = word(&h[50..]);
    require((1..=4096).contains(&count) && shift <= 16)?;
    require(
        segments >= ne + 64
            && segments + 8 * count <= resources
            && resources <= names
            && names <= modules,
    )?;
    require(modules + 2 * word(&h[30..]) <= imports && imports <= entries)?;
    let tables = entries + word(&h[6..]);
    let mut end = tables;
    let size = word(&h[32..]);
    if size != 0 {
        let at = u32::from_le_bytes(h[44..48].try_into().unwrap()) as u64;
        require(at >= tables)?;
        end = end.max(at + size);
    }
    let mut stored = false;
    for i in 0..count {
        let seg = read::<8>(v, segments + 8 * i)?;
        let start = word(&seg) << shift;
        if start == 0 {
            continue;
        }
        let flags = word(&seg[4..]);
        require(start >= tables && flags & 8 == 0)?;
        let len = word(&seg[2..]);
        let mut stop = start + if len == 0 { 65536 } else { len };
        if flags & 0x100 != 0 {
            let n = word(&read::<2>(v, stop)?);
            stop += 2 + 8 * n;
        }
        stored = true;
        end = end.max(stop);
    }
    require(stored)?;
    if resources < names {
        // A list of type records, each followed by count resource records.
        let shift = word(&read::<2>(v, resources)?);
        require(shift <= 16)?;
        let mut pos = resources + 2;
        while pos + 2 <= names {
            let kind = word(&read::<2>(v, pos)?);
            if kind == 0 {
                return Ok(end);
            }
            let n = word(&read::<2>(v, pos + 2)?);
            pos += 8;
            require(n > 0 && pos + 12 * n <= names)?;
            for _ in 0..n {
                let item = read::<4>(v, pos)?;
                let at = word(&item) << shift;
                let len = word(&item[2..]) << shift;
                require(at >= tables && len > 0)?;
                end = end.max(at + len);
                pos += 12;
            }
        }
        return Err(Error::Invalid);
    }
    Ok(end)
}
