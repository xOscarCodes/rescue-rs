use super::*;

// Search bounded windows, including markers split over two windows. A marker
// is only a lead. A directory must also point back into this candidate.
fn search(v: &View<'_>, marker: &[u8], limit: u64, check: fn(&View<'_>, u64) -> End) -> End {
    let mut buffer = vec![0; 65536];
    let mut p = 0;
    let mut attempts = 0;
    let end = v.len().min(limit);
    while end - p >= marker.len() as u64 {
        let n = (end - p).min(buffer.len() as u64) as usize;
        v.read_at(p, &mut buffer[..n])?;
        for i in memchr::memmem::find_iter(&buffer[..n], marker) {
            require!(attempts < 64);
            attempts += 1;
            if let Some(size) = check(v, p + i as u64)? {
                return Ok(Some(size));
            }
        }
        p += (n + 1 - marker.len()) as u64;
    }
    Ok(None)
}

pub(super) fn x3f(v: &View<'_>) -> End {
    let header = read::<40>(v, 0)?;
    require!(&header[..4] == b"FOVb" && matches!(le16(&header[6..]), 2 | 3));
    require!(
        le32(&header[28..]) > 0
            && le32(&header[32..]) > 0
            && matches!(le32(&header[36..]), 0 | 90 | 180 | 270)
    );
    search(v, b"SECd", 256 << 20, x3f_directory)
}

fn x3f_directory(v: &View<'_>, dir: u64) -> End {
    let h = read::<8>(v, dir + 4)?;
    let count = le32(&h[4..]);
    require!(le16(&h[2..]) == 2 && (1..=64).contains(&count));
    let ptr = dir + 12 + 12 * count;
    require!(ptr + 4 <= v.len() && le32(&read::<4>(v, ptr)?) == dir);
    let mut ranges = Vec::new();
    let mut image = false;
    for i in 0..count {
        let entry = read::<12>(v, dir + 12 + i * 12)?;
        let off = le32(&entry);
        let len = le32(&entry[4..]);
        require!(off >= 40 && len >= 8 && off + len <= dir);
        let magic = read::<4>(v, off)?;
        match &entry[8..] {
            b"IMAG" | b"IMA2" => {
                require!(&magic == b"SECi" && len > 28);
                let dims = read::<8>(v, off + 16)?;
                require!(le32(&dims) > 0 && le32(&dims[4..]) > 0);
                image = true;
            }
            b"PROP" => require!(&magic == b"SECp" && len >= 24),
            b"CAMF" => require!(&magic == b"SECc" && len >= 28),
            _ => return Ok(None),
        }
        ranges.push((off, off + len));
    }
    ranges.sort_unstable();
    require!(image && ranges.windows(2).all(|pair| pair[0].1 <= pair[1].0));
    Ok(Some(ptr + 4))
}

const MAGIC: u64 = 0x0abeceda;
const TRAILER: &[u8] = b"ND2 CHUNK MAP SIGNATURE 0000001!";

pub(super) fn nd2(v: &View<'_>) -> End {
    let h = read::<54>(v, 0)?;
    require!(
        le32(&h) == MAGIC
            && le32(&h[4..]) == 32
            && le64(&h[8..]) == 64
            && &h[16..51] == b"ND2 FILE SIGNATURE CHUNK NAME01!Ver"
            && matches!(h[51], b'2' | b'3')
            && h[52] == b'.'
            && h[53].is_ascii_digit()
    );
    search(v, TRAILER, 1 << 30, nd2_map)
}

fn nd2_map(v: &View<'_>, trailer: u64) -> End {
    let dir = le64(&read::<8>(v, trailer + 32)?);
    require!(dir >= 112 && dir < trailer && trailer - dir >= 48 && trailer - dir <= 8 << 20);
    let h = read::<48>(v, dir)?;
    let name_len = le32(&h[4..]);
    require!(
        le32(&h) == MAGIC
            && (32..=65536).contains(&name_len)
            && &h[16..] == b"ND2 FILEMAP SIGNATURE NAME 0001!"
    );
    let start = dir + 16 + name_len;
    require!(start < trailer && le64(&h[8..]) == trailer + 40 - start);
    let mut map = vec![0; (trailer - start) as usize];
    v.read_at(start, &mut map)?;
    let mut entries = &map[..];
    let mut ranges = Vec::new();
    let mut image = false;
    while !entries.is_empty() {
        // Some writers duplicate the map pointer inside the chunk,
        // then zero-pad to the final 40-byte footer.
        if entries.starts_with(TRAILER) {
            require!(
                entries.len() >= 40
                    && le64(&entries[32..]) == dir
                    && entries[40..].iter().all(|&b| b == 0)
            );
            break;
        }
        require!(ranges.len() < 131072);
        let Some(i) = memchr::memchr(b'!', entries) else {
            return Ok(None);
        };
        require!((1..256).contains(&i) && entries.len() >= i + 17);
        let name = &entries[..=i];
        let pos = le64(&entries[i + 1..]);
        let len = le64(&entries[i + 9..]);
        require!(pos < dir && dir - pos >= 16);
        let chunk = read::<16>(v, pos)?;
        let field = le32(&chunk[4..]);
        require!(
            le32(&chunk) == MAGIC
                && (name.len() as u64..=65536).contains(&field)
                && field <= dir - pos - 16
                && len <= dir - pos - 16 - field
                && len == le64(&chunk[8..])
        );
        let mut actual = [0; 256];
        v.read_at(pos + 16, &mut actual[..name.len()])?;
        require!(name == &actual[..name.len()]);
        ranges.push((pos, pos + 16 + field + len));
        if let Some(seq) = name[..i].strip_prefix(b"ImageDataSeq|") {
            require!(!seq.is_empty() && seq.iter().all(u8::is_ascii_digit) && len > 8);
            image = true;
        }
        entries = &entries[i + 17..];
    }
    ranges.sort_unstable();
    require!(image && ranges.windows(2).all(|pair| pair[0].1 <= pair[1].0));
    Ok(Some(trailer + 40))
}
