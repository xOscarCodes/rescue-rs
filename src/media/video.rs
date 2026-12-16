use super::*;

pub(super) fn asf(v: &View<'_>) -> Probe {
    let h = read::<30>(v, 0)?;
    let end = le64(&h[16..]);
    let n = le32(&h[24..]);
    require!(
        (2..=65535).contains(&n) && h[28..] == [1, 2] && (30 + 24 * n..=1 << 32).contains(&end)
    );
    let mut p = 30;
    let mut size = 0;
    let mut stream = false;
    let mut ext = "asf";
    for _ in 0..n {
        require!(p + 24 <= end);
        let obj = read::<24>(v, p)?;
        let len = le64(&obj[16..]);
        require!((24..=end - p).contains(&len));
        match &obj[..16] {
            b"\xa1\xdc\xab\x8c\x47\xa9\xcf\x11\x8e\xe4\0\xc0\x0c\x20\x53\x65" => {
                require!(len >= 104 && size == 0);
                size = le64(&read::<8>(v, p + 40)?);
                require!((end + 50..=i64::MAX as u64).contains(&size));
            }
            b"\x91\x07\xdc\xb7\xb7\xa9\xcf\x11\x8e\xe6\0\xc0\x0c\x20\x53\x65" => {
                require!(len >= 78);
                stream = true;
                match &read::<16>(v, p + 24)? {
                    b"\xc0\xef\x19\xbc\x4d\x5b\xcf\x11\xa8\xfd\0\x80\x5f\x5c\x44\x2b" => {
                        ext = "wmv"
                    }
                    b"\x40\x9e\x69\xf8\x4d\x5b\xcf\x11\xa8\xfd\0\x80\x5f\x5c\x44\x2b"
                        if ext != "wmv" =>
                    {
                        ext = "wma"
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        p += len;
    }
    require!(p == end && stream && size > 0);
    let data = read::<24>(v, end)?;
    require!(
        &data[..16] == b"\x36\x26\xb2\x75\x8e\x66\xcf\x11\xa6\xd9\0\xaa\0\x62\xce\x6c"
            && (50..=size - end).contains(&le64(&data[16..]))
    );
    found(v, ext, size)
}

// Read an EBML element ID and an explicit size. The ID keeps its marker.
// Unknown lengths cannot delimit a contiguous file in a disk image.
fn element(v: &View<'_>, mut p: u64) -> io::Result<Option<(u64, u64, u64)>> {
    let mut id = 0;
    let mut size = 0;
    for (max, out) in [(4, &mut id), (8, &mut size)] {
        let b = read::<1>(v, p)?[0];
        let len = 1 + b.leading_zeros();
        require!(len <= max);
        *out = u64::from(if max == 4 { b } else { b ^ (128 >> (len - 1)) });
        p += 1;
        for _ in 1..len {
            *out = (*out << 8) + u64::from(read::<1>(v, p)?[0]);
            p += 1;
        }
        require!(max == 4 || *out != (1 << (7 * len)) - 1);
    }
    Ok(Some((id, p, p + size)))
}

pub(super) fn matroska(v: &View<'_>) -> Probe {
    let Some((_, mut p, end)) = element(v, 0)? else {
        return Ok(None);
    };
    require!(end <= 65536);
    let mut ext = None;
    while p < end {
        let Some((id, start, next)) = element(v, p)? else {
            return Ok(None);
        };
        require!(next <= end);
        if id == 0x4282 {
            require!(ext.is_none());
            ext = match next - start {
                4 if &read::<4>(v, start)? == b"webm" => Some("webm"),
                8 if &read::<8>(v, start)? == b"matroska" => Some("mkv"),
                _ => return Ok(None),
            };
        }
        p = next;
    }
    let Some(ext) = ext else { return Ok(None) };
    let Some((0x18538067, mut p, end)) = element(v, end)? else {
        return Ok(None);
    };
    let (mut info, mut tracks, mut cluster) = (false, false, false);
    for _ in 0..1_000_000 {
        if p == end {
            break;
        }
        let Some((id, start, next)) = element(v, p)? else {
            return Ok(None);
        };
        require!(next <= end);
        match id {
            0x1549a966 => info = next > start,
            0x1654ae6b => tracks = next > start,
            0x1f43b675 => cluster = next > start,
            0x1a45dfa3 | 0x18538067 => return Ok(None),
            _ => {}
        }
        p = next;
    }
    require!(p == end && info && tracks && cluster);
    found(v, ext, end)
}

pub(super) fn flv(v: &View<'_>) -> Probe {
    let h = read::<9>(v, 0)?;
    let mut p = be32(&h[5..]);
    require!(matches!(h[4], 1 | 4 | 5) && p >= 9 && read::<4>(v, p)? == [0; 4]);
    p += 4;
    let mut media = false;
    for _ in 0..2_000_000 {
        if p == v.len() || !matches!(read::<1>(v, p)?[0], 8 | 9 | 18) {
            require!(media);
            return found(v, "flv", p);
        }
        let tag = read::<11>(v, p)?;
        require!(tag[8..] == [0; 3]);
        let len = 11 + be24(&tag[1..]);
        require!(len > 11 && be32(&read::<4>(v, p + len)?) == len);
        media |= tag[0] != 18;
        p += len + 4;
    }
    Ok(None)
}

pub(super) fn real(v: &View<'_>) -> Probe {
    let h = read::<18>(v, 0)?;
    let mut p = be32(&h[4..]);
    let count = be32(&h[14..]);
    require!(p == 18 && be16(&h[8..]) <= 1 && (2..=65536).contains(&count));
    let mut data = false;
    let mut properties = false;
    for _ in 0..65536 {
        if data && (v.len() - p < 4 || &read::<4>(v, p)? != b"INDX") {
            return found(v, "rm", p);
        }
        let obj = read::<10>(v, p)?;
        let mut len = be32(&obj[4..]);
        require!(len >= 10);
        match &obj[..4] {
            b"PROP" => {
                require!(len >= 50);
                properties = true;
            }
            b"DATA" => {
                require!(properties && len >= 18);
                let packets = be32(&read::<4>(v, p + 10)?);
                require!((1..=4_000_000).contains(&packets));
                let mut q = p + 18;
                for _ in 0..packets {
                    let h = read::<4>(v, q)?;
                    let n = be16(&h[2..]);
                    require!(be16(&h) <= 1 && n >= 12 && q + n <= p + len);
                    q += n;
                }
                // FFmpeg's RM muxer counts the object header twice and
                // appends an eight-byte terminator after the final packet.
                if q + 18 == p + len && read::<8>(v, q)? == [0; 8] {
                    len -= 10;
                } else {
                    require!(q == p + len);
                }
                data = true;
            }
            b"MDPR" | b"CONT" | b"INDX" => {}
            _ => return Ok(None),
        }
        p += len;
        if p > v.len() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
    Ok(None)
}

pub(super) fn mpeg(v: &View<'_>) -> Probe {
    if read::<1>(v, 3)?[0] == 0xb3 {
        return elementary(v);
    }
    let mut p = 0;
    let mut packets = 0;
    for _ in 0..4_000_000 {
        if p > v.len() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if p + 4 > v.len() || read::<3>(v, p)? != [0, 0, 1] {
            require!(packets >= 2);
            return found(v, "mpg", p);
        }
        match read::<1>(v, p + 3)?[0] {
            0xba => {
                let h = read::<8>(v, p + 4)?;
                if h[0] & 0xc4 == 0x44 {
                    require!(
                        h[2] & 4 != 0
                            && h[4] & 4 != 0
                            && h[5] & 1 != 0
                            && read::<1>(v, p + 12)?[0] & 3 == 3
                    );
                    p += 14 + u64::from(read::<1>(v, p + 13)?[0] & 7);
                } else {
                    require!(
                        h[0] & 0xf1 == 0x21 && h[2] & 1 != 0 && h[4] & 1 != 0 && h[7] & 1 != 0
                    );
                    p += 12;
                }
            }
            0xb9 => {
                require!(packets > 0);
                return found(v, "mpg", p + 4);
            }
            id @ 0xbb..=0xff => {
                let len = be16(&read::<2>(v, p + 4)?);
                require!(len > 0);
                if matches!(id, 0xbd | 0xc0..=0xef) {
                    packets += 1;
                }
                p += 6 + len;
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}

fn elementary(v: &View<'_>) -> Probe {
    let h = read::<8>(v, 4)?;
    require!(
        be24(&h) >> 12 > 0
            && be24(&h) & 0xfff != 0
            && h[3] >> 4 != 0
            && (1..=8).contains(&(h[3] & 15))
            && h[6] & 32 != 0
    );
    let mut p = 12;
    let mut picture = false;
    let mut slice = false;
    let mut b = [0; 16384];
    while p + 4 <= v.len() {
        let n = (v.len() - p).min(b.len() as u64) as usize;
        v.read_at(p, &mut b[..n])?;
        for i in memchr::memmem::find_iter(&b[..n - 1], b"\0\0\x01") {
            match b[i + 3] {
                0 => picture = true,
                1..=0xaf if picture => slice = true,
                0xb7 if slice => return found(v, "mpg", p + i as u64 + 4),
                0xb9.. => return Ok(None),
                _ => {}
            }
        }
        p += (n - 3) as u64;
    }
    if slice {
        Err(io::ErrorKind::UnexpectedEof.into())
    } else {
        Ok(None)
    }
}

pub(super) fn swf(v: &View<'_>) -> Probe {
    let h = read::<8>(v, 0)?;
    let len = le32(&h[4..]);
    require!((1..=50).contains(&h[3]) && len >= 16);
    match h[0] {
        b'F' => {
            let rect = read::<1>(v, 8)?[0] >> 3;
            require!(rect > 0 && len >= 14 + (5 + 4 * u64::from(rect)).div_ceil(8));
            require!(read::<2>(v, len - 2)? == [0, 0]);
            found(v, "swf", len)
        }
        b'Z' => {
            let z = read::<9>(v, 8)?;
            let size = le32(&z);
            require!(h[3] >= 13 && size >= 5 && z[4] < 225 && le32(&z[5..]) >= 4096);
            found(v, "swf", 17 + size)
        }
        _ => {
            require!(h[3] >= 6 && len <= 256 << 20);
            inflate_swf(v, len - 8)
        }
    }
}

fn inflate_swf(v: &View<'_>, size: u64) -> Probe {
    use flate2::{Decompress, FlushDecompress, Status};
    let mut z = Decompress::new(true);
    let mut input = [0; 8192];
    let mut output = [0; 8192];
    let mut tail = [1, 1];
    let mut start = 0;
    let mut end = 0;
    loop {
        let old = (z.total_in(), z.total_out());
        if start == end {
            start = 0;
            end = (v.len() - 8 - old.0).min(8192) as usize;
            v.read_at(8 + old.0, &mut input[..end])?;
        }
        let Ok(status) = z.decompress(&input[start..end], &mut output, FlushDecompress::None)
        else {
            return Ok(None);
        };
        let written = (z.total_out() - old.1) as usize;
        start += (z.total_in() - old.0) as usize;
        require!(z.total_out() <= size);
        if old.1 == 0 && written > 0 {
            require!(output[0] >> 3 != 0);
        }
        if written >= 2 {
            tail.copy_from_slice(&output[written - 2..written]);
        }
        if written == 1 {
            tail = [tail[1], output[0]];
        }
        if status == Status::StreamEnd {
            require!(z.total_out() == size && tail == [0, 0]);
            return found(v, "swf", 8 + z.total_in());
        }
        if end == 0 && written == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        require!(old != (z.total_in(), z.total_out()));
        if v.cancelled() {
            return Err(io::Error::other("cancelled"));
        }
    }
}

// Begin at a PSI table boundary (PAT or SDT). A raw sync byte would
// generate a candidate every 256 bytes on random media.
pub(super) fn transport(v: &View<'_>, ext: &str) -> Probe {
    let prefix = if ext == "m2ts" { 4 } else { 0 };
    let stride = 188 + prefix;
    let mut p = 0;
    let mut pat = false;
    let mut payload = false;
    for _ in 0..16_000_000 {
        if p + prefix + 5 > v.len() {
            break;
        }
        let h = read::<5>(v, p + prefix)?;
        let control = h[3] >> 4 & 3;
        if h[0] != 71 || control == 0 {
            break;
        }
        if control == 2 && h[4] != 183 || control == 3 && h[4] > 182 {
            return Ok(None);
        }
        let pid = be16(&h[1..]) & 0x1fff;
        if pid == 0 && h[1] & 64 != 0 && control & 1 != 0 && !pat {
            let start = if control == 3 { 5 + u64::from(h[4]) } else { 4 };
            let pos = p + prefix + start;
            let table = pos + 1 + u64::from(read::<1>(v, pos)?[0]);
            require!(table + 8 <= p + stride);
            let header = read::<8>(v, table)?;
            require!(
                header[0] == 0
                    && header[1] & 0xf0 == 0xb0
                    && (13..=1021).contains(&(be16(&header[1..]) & 4095))
            );
            pat = true;
        }
        payload |= (32..8191).contains(&pid) && control & 1 != 0;
        p += stride;
    }
    require!(pat && payload && p >= 5 * stride && p < 16_000_000 * stride);
    found(v, ext, p)
}
