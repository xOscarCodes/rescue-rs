//! MZ with Windows NE or PE, plus the DOS stub + i386 COFF fallback.
use super::*;

pub(super) fn probe(v: &View<'_>) -> Result<Extent> {
    require(v.len() >= 64)?;
    let dos = read::<64>(v, 0)?;
    require(&dos[..2] == b"MZ")?;
    let pe = le32(&dos[60..]);
    if (64..=1 << 20).contains(&pe) && pe + 24 <= v.len() {
        let h = read::<24>(v, pe)?;
        if &h[..2] == b"NE" {
            return estimate("exe", v, pe + 24);
        }
        if &h[..4] == b"PE\0\0" {
            return portable(v, pe + 24, &h);
        }
    }
    let tail = le16(&dos[2..]);
    let pages = le16(&dos[4..]);
    require(tail <= 512 && pages > 0 && le16(&dos[10..]) <= le16(&dos[12..]))?;
    let coff = (pages - 1) * 512 + if tail == 0 { 512 } else { tail };
    require(coff >= 64 && coff + 2 <= v.len() && read::<2>(v, coff)? == [0x4c, 1])?;
    estimate("exe", v, coff + 2)
}

fn portable(v: &View<'_>, optional: u64, h: &[u8; 24]) -> Result<Extent> {
    let sections = le16(&h[6..]);
    let flags = le16(&h[22..]);
    require(flags & 0x2002 != 0 && (1..=96).contains(&sections))?;
    let ext = if flags & 0x2000 != 0 { "dll" } else { "exe" };
    let length = le16(&h[20..]);
    require(length >= 96 && optional + 96 <= v.len())?;
    let table = optional + length;
    let mut end = table + 40 * sections;
    let opt = read::<96>(v, optional)?;
    let dirs = match le16(&opt) {
        0x10b => 96,
        0x20b if length >= 112 => 112,
        _ => return Err(Failure::Reject),
    };
    end = end.max(le32(&opt[60..]));
    // The certificate table is exceptional: the address is already a
    // file offset, not an RVA. This also covers signed executables.
    if length >= dirs + 40 && le32(&read::<4>(v, optional + dirs - 4)?) >= 5 {
        let cert = read::<8>(v, optional + dirs + 32)?;
        if le32(&cert[4..]) > 0 {
            end = end.max(le32(&cert) + le32(&cert[4..]));
        }
    }
    for i in 0..sections {
        let s = read::<40>(v, table + i * 40)?;
        if le32(&s[16..]) != 0 {
            end = end.max(le32(&s[20..]) + le32(&s[16..]));
        }
        if le16(&s[32..]) != 0 {
            end = end.max(le32(&s[24..]) + 10 * le16(&s[32..]));
        }
        if le16(&s[34..]) != 0 {
            end = end.max(le32(&s[28..]) + 6 * le16(&s[34..]));
        }
    }
    let symbols = le32(&h[16..]);
    if symbols > 0 {
        let names = le32(&h[12..]) + 18 * symbols;
        end = end.max(names);
        if names + 4 <= v.len() {
            let n = le32(&read::<4>(v, names)?);
            if (4..=16 << 20).contains(&n) {
                end = end.max(names + n);
            }
        }
    }
    structural(ext, v, end)
}
