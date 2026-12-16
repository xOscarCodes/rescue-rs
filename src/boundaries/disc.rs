//! AVCHD navigation files registered by file_{bdm,cpi,mpl}.c.
//! Addresses are file-relative. Section lengths exclude the length word.
use crate::View;
use std::io;

fn read<const N: usize>(v: &View<'_>, at: u64) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    v.read_at(at, &mut bytes)?;
    Ok(bytes)
}

fn short(v: &View<'_>, at: u64) -> io::Result<u64> {
    Ok(u16::from_be_bytes(read(v, at)?) as u64)
}

fn word(v: &View<'_>, at: u64) -> io::Result<u64> {
    Ok(u32::from_be_bytes(read(v, at)?) as u64)
}

pub(super) fn boundary(key: &str, v: &View<'_>) -> io::Result<Option<u64>> {
    match parse(key, v) {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
        result => result,
    }
}

fn parse(key: &str, v: &View<'_>) -> io::Result<Option<u64>> {
    // The first section always begins at 40. One pointer per following
    // section, then one pointer to optional ExtensionData (zero if absent).
    let count = match (key, &read::<8>(v, 0)?) {
        ("bdm", b"MOBJ0100") => 1,
        ("bdm", b"INDX0100") => 2,
        ("mpl", b"MPLS0100") => 3,
        ("cpi", b"HDMV0100") => 5,
        _ => return Ok(None),
    };
    let mut sections = [(0, 0); 5];
    let mut end = 40;
    let mut start = 40;
    for (i, section) in sections[..count].iter_mut().enumerate() {
        if start < end || start + 4 > v.len() {
            return Ok(None);
        }
        let len = word(v, start)?;
        end = start + 4 + len;
        if end > v.len() {
            return Ok(None);
        }
        *section = (start + 4, len);
        start = word(v, 8 + i as u64 * 4)?;
    }
    // Match payload positions and sizes in on-disk order.
    let valid = match sections[..count] {
        [(p, len)] => objects(v, p, len)?,
        [(_, 34), (p, len)] if len >= 26 => {
            // First playback and top menu objects, then counted titles.
            let first = word(v, p)? >> 30;
            let menu = word(v, p + 12)? >> 30;
            matches!(first, 1 | 2) && matches!(menu, 1 | 2) && len == 26 + 12 * short(v, p + 24)?
        }
        [(_, 14), (p, len), (marks, n)] if n >= 2 => {
            playlist(v, p, len)? && n == 2 + 14 * short(v, marks)?
        }
        [(info, size), (seq, a), (program, b), (map, c), (_, 0)] if size >= 146 => {
            // ClipInfo includes 128 reserved bytes and sized TS_type_info.
            // Only the empty ClipMark layout is handled.
            146 + short(v, info + 144)? <= size
                && sequences(v, seq, a)?
                && programs(v, program, b)?
                && entry_points(v, map, c)?
        }
        _ => false,
    };
    if !valid {
        return Ok(None);
    }
    if start == 0 {
        return Ok(Some(end));
    }
    if start < end || start + 12 > v.len() {
        return Ok(None);
    }
    extension(v, start)
}

fn objects(v: &View<'_>, p: u64, len: u64) -> io::Result<bool> {
    if len < 6 {
        return Ok(false);
    }
    let n = short(v, p + 4)?;
    if !(1..=4096).contains(&n) {
        return Ok(false);
    }
    let mut at = p + 6;
    for _ in 0..n {
        if at + 4 > p + len {
            return Ok(false);
        }
        at += 4 + 12 * short(v, at + 2)?; // navigation commands
    }
    Ok(at == p + len)
}

fn playlist(v: &View<'_>, p: u64, len: u64) -> io::Result<bool> {
    if len < 6 {
        return Ok(false);
    }
    let items = short(v, p + 2)?;
    let paths = short(v, p + 4)?;
    if items == 0 || items + paths > 4096 {
        return Ok(false);
    }
    let mut at = p + 6;
    for _ in 0..items {
        if at + 50 > p + len {
            return Ok(false);
        }
        let size = short(v, at)?;
        let clip = read::<11>(v, at + 2)?;
        if size < 48
            || at + 2 + size > p + len
            || !clip[..5].iter().all(u8::is_ascii_digit)
            || !matches!(&clip[5..9], b"M2TS" | b"FMTS")
        {
            return Ok(false);
        }
        // Optional alternate camera angles precede the stream table.
        let mut table = at + 34;
        if clip[10] & 0x10 != 0 {
            let angles = read::<1>(v, table)?[0] as u64;
            if angles == 0 {
                return Ok(false);
            }
            table += 2 + 10 * (angles - 1);
        }
        at += 2 + size;
        if table + 16 > at || table + 2 + short(v, table)? != at {
            return Ok(false);
        }
    }
    for _ in 0..paths {
        if at + 10 > p + len {
            return Ok(false);
        }
        let size = word(v, at)?;
        if size < 6 {
            return Ok(false);
        }
        at += 4 + size;
    }
    Ok(at == p + len)
}

fn sequences(v: &View<'_>, p: u64, len: u64) -> io::Result<bool> {
    if len < 2 {
        return Ok(false);
    }
    let n = read::<1>(v, p + 1)?[0];
    let mut at = p + 2;
    for _ in 0..n {
        if at + 6 > p + len {
            return Ok(false);
        }
        at += 6 + 14 * read::<1>(v, at + 4)?[0] as u64;
    }
    Ok(n > 0 && at == p + len)
}

fn programs(v: &View<'_>, p: u64, len: u64) -> io::Result<bool> {
    if len < 2 {
        return Ok(false);
    }
    let n = read::<1>(v, p + 1)?[0];
    let mut at = p + 2;
    let mut streams = 0;
    for _ in 0..n {
        if at + 8 > p + len {
            return Ok(false);
        }
        let count = read::<1>(v, at + 6)?[0];
        streams += count as usize;
        if streams > 4096 {
            return Ok(false);
        }
        at += 8;
        for _ in 0..count {
            if at + 3 > p + len {
                return Ok(false);
            }
            at += 3 + read::<1>(v, at + 2)?[0] as u64;
        }
    }
    Ok(streams > 0 && at == p + len)
}

fn entry_points(v: &View<'_>, p: u64, len: u64) -> io::Result<bool> {
    if len < 4 {
        return Ok(len == 0);
    }
    let n = read::<1>(v, p + 3)?[0] as u64;
    let mut end = p + 4 + 12 * n;
    if end > p + len {
        return Ok(false);
    }
    for i in 0..n {
        let at = p + 4 + 12 * i;
        // Coarse and fine counts occupy the final 34 bits before
        // the stream address, which is relative to EP_map (p + 2).
        let counts = u64::from_be_bytes(read(v, at)?);
        let coarse = (counts >> 18) & 0xffff;
        let fine = counts & 0x3ffff;
        let stream = p + 2 + word(v, at + 8)?;
        if stream < end || stream + 4 > p + len {
            return Ok(false);
        }
        let offset = word(v, stream)?;
        if offset < 4 + 8 * coarse {
            return Ok(false);
        }
        end = stream + offset + 4 * fine;
    }
    Ok(end <= p + len)
}

fn extension(v: &View<'_>, start: u64) -> io::Result<Option<u64>> {
    // Extension addresses include the leading length word and are relative
    // to this section. Only accept ordered, disjoint entries.
    let total = 4 + word(v, start)?;
    let mut data = word(v, start + 4)?;
    let count = read::<1>(v, start + 11)?[0] as u64;
    if start + total > v.len() || count == 0 || data >= total || data < 12 + count * 12 {
        return Ok(None);
    }
    for i in 0..count {
        let entry = start + 12 + i * 12;
        let offset = word(v, entry + 4)?;
        let size = word(v, entry + 8)?;
        if offset < data || size == 0 || offset + size > total {
            return Ok(None);
        }
        data = offset + size;
    }
    Ok((data == total).then_some(start + total))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn probe(key: &str, bytes: &[u8]) -> Option<u64> {
        let mut f = tempfile::tempfile().unwrap();
        f.write_all(&[0xaa; 31]).unwrap();
        f.write_all(bytes).unwrap();
        let cancel = crate::Cancel::default();
        let v = View::new(&f, 31, bytes.len() as u64, &cancel).unwrap();
        boundary(key, &v).unwrap()
    }

    fn check(key: &str, bytes: &[u8]) {
        let mut padded = bytes.to_vec();
        padded.extend([0xcc; 100]);
        assert_eq!(probe(key, &padded), Some(bytes.len() as u64));
        assert_eq!(probe(key, &bytes[..bytes.len() - 1]), None);
    }

    fn set(b: &mut [u8], i: usize, value: usize) {
        b[i..i + 4].copy_from_slice(&(value as u32).to_be_bytes());
    }

    fn section(b: &mut Vec<u8>, pointer: usize, size: usize) -> usize {
        let start = b.len();
        if start > 40 {
            set(b, pointer, start);
        }
        b.resize(start + 4 + size, 0);
        set(b, start, size);
        start + 4
    }

    fn header(tag: &[u8; 8]) -> Vec<u8> {
        let mut b = vec![0; 40];
        b[..8].copy_from_slice(tag);
        b
    }

    #[test]
    fn index_titles_and_extension_ranges() {
        let mut b = header(b"INDX0100");
        section(&mut b, 0, 34);
        let titles = section(&mut b, 8, 38);
        for i in [0, 12, 26] {
            b[titles + i] = 0x40;
        }
        b[titles + 25] = 1;
        check("bdm", &b);

        b.resize(128, 0);
        let p = section(&mut b, 12, 48);
        set(&mut b, p, 36);
        b[p + 7] = 2;
        for (i, offset) in [(8, 36), (20, 44)] {
            set(&mut b, p + i, i);
            set(&mut b, p + i + 4, offset);
            set(&mut b, p + i + 8, 8);
        }
        check("bdm", &b);
        for (i, value) in [
            (8, 76),
            (12, 119),
            (p, 32),
            (p + 24, 42),
            (p + 28, 9),
            (p + 28, 7),
        ] {
            let mut bad = b.clone();
            set(&mut bad, i, value);
            assert_eq!(probe("bdm", &bad), None);
        }
        b[titles + 25] = 2;
        assert_eq!(probe("bdm", &b), None);
    }

    #[test]
    fn movie_objects_require_complete_commands() {
        let mut b = header(b"MOBJ0100");
        let p = section(&mut b, 0, 50);
        b[p + 5] = 2;
        b[p + 9] = 1;
        b[p + 25] = 2;
        check("bdm", &b);
        assert_eq!(probe("mpl", &b), None);
        b[p + 25] = 1;
        assert_eq!(probe("bdm", &b), None);
        set(&mut b, 40, u32::MAX as usize);
        assert_eq!(probe("bdm", &b), None);
    }

    #[test]
    fn playlist_items_and_marks() {
        let mut b = header(b"MPLS0100");
        let app = section(&mut b, 0, 14);
        b[app + 1] = 1;
        b.resize(64, 0);
        let list = section(&mut b, 8, 56);
        b[list + 3] = 1;
        b[list + 7] = 48;
        b[list + 8..list + 17].copy_from_slice(b"00013M2TS");
        b[list + 18] = 1;
        b[list + 41] = 14;
        let marks = section(&mut b, 12, 16);
        b[marks + 1] = 1;
        b[marks + 3] = 1;
        check("mpl", &b);
        for i in [list + 3, list + 7, list + 12, list + 41, marks + 1] {
            let mut bad = b.clone();
            bad[i] = 0;
            assert_eq!(probe("mpl", &bad), None);
        }
        set(&mut b, 16, 0xffff_fff0);
        assert_eq!(probe("mpl", &b), None);
    }

    #[test]
    fn clip_addresses_sequences_and_program_streams() {
        let mut b = header(b"HDMV0100");
        let info = section(&mut b, 0, 176);
        b[info + 2] = 1;
        b[info + 3] = 1;
        b[info + 145] = 30;
        b[info + 147..info + 151].copy_from_slice(b"HDMV");
        let seq = section(&mut b, 8, 22);
        b[seq + 1] = 1;
        b[seq + 6] = 1;
        let program = section(&mut b, 12, 34);
        b[program + 1] = 1;
        b[program + 8] = 1;
        b[program + 12] = 21;
        b[program + 13] = 0x1b;
        let map = section(&mut b, 16, 32);
        b[map + 1] = 1;
        b[map + 3] = 1;
        set(&mut b, map + 8, (1 << 18) + 1);
        set(&mut b, map + 12, 14);
        set(&mut b, map + 16, 12);
        section(&mut b, 20, 0);
        check("cpi", &b);
        for i in [
            info + 145,
            seq + 6,
            program + 12,
            map + 11,
            map + 15,
            11,
            19,
            23,
        ] {
            let mut bad = b.clone();
            bad[i] += 1;
            assert_eq!(probe("cpi", &bad), None);
        }
    }

    #[test]
    fn cancelled_source_propagates() {
        let f = tempfile::tempfile().unwrap();
        let c = crate::Cancel::default();
        let v = View::new(&f, 0, 40, &c).unwrap();
        c.cancel();
        assert!(boundary("cpi", &v).is_err());
    }
}
