use super::*;

pub(super) fn hdf(v: &View<'_>) -> Probe {
    let mut pos = 4;
    let mut end = 4;
    let mut descriptors = RECORDS;
    let mut data = Vec::new();
    loop {
        let h = read::<6>(v, pos)?;
        let count = be16(&h) as usize;
        require!(count != 0 && count <= descriptors);
        descriptors -= count;
        data.resize(count * 12, 0);
        v.read_at(pos + 6, &mut data)?;
        pos += 6 + count as u64 * 12;
        end = end.max(pos);
        for entry in data.as_chunks::<12>().0 {
            let offset = be32(&entry[4..]);
            if offset != 0xffff_ffff && be16(entry) != 1 {
                end = end.max(offset + be32(&entry[8..]));
            }
        }
        let next = be32(&h[2..]);
        require!(end <= 0x7fff_ffff);
        if next == 0 {
            // HDF4 writers extend the last allocated data block by a null byte.
            if end < v.len() && end < 0x7fff_ffff && read::<1>(v, end)? == [0] {
                end += 1
            }
            return found(v, "hdf", end);
        }
        require!(next >= pos && next <= 0x7fff_ffff);
        pos = next;
    }
}

pub(super) fn pdb(v: &View<'_>) -> Probe {
    require!(v.len() >= 81);
    let h = read::<81>(v, 0)?;
    require!(
        h[50..52].iter().all(u8::is_ascii_digit)
            && h[52] == b'-'
            && h[53..56].iter().all(u8::is_ascii_uppercase)
            && h[56] == b'-'
            && h[57..59].iter().all(u8::is_ascii_digit)
            && h[59..62] == [32; 3]
            && h[66..70] == [32; 4]
    );
    let eol: &[u8] = match h[80] {
        b'\n' => b"\n",
        b'\r' => b"\r\n",
        _ => return Ok(None),
    };
    let width = 80 + eol.len();
    let mut buf = vec![0; 512 * width];
    let mut pos = 0;
    let end = v.len().min(LIMIT) / width as u64 * width as u64;
    while pos < end {
        let n = (end - pos).min(buf.len() as u64) as usize;
        v.read_at(pos, &mut buf[..n])?;
        for row in buf[..n].chunks_exact(width) {
            if &row[80..] != eol || (pos > 0 && row.starts_with(b"HEADER    ")) {
                return found(v, "pdb", pos);
            }
            pos += width as u64;
            if row.starts_with(b"END   ") {
                return found(v, "pdb", pos);
            }
        }
    }
    found(v, "pdb", pos)
}

const BLOCK: u64 = 2880;

#[derive(Default)]
struct Header {
    unit: Option<u64>,
    axes: Option<usize>,
    dimensions: Vec<u64>,
    pcount: Option<u64>,
    gcount: Option<u64>,
    groups: bool,
    checksum: bool,
    datasum: Option<u32>,
}
impl Header {
    fn card(&mut self, card: &str) -> Option<()> {
        // Headers have already passed the printable ASCII check.
        let key = card[..8].trim_end();
        let value = card[8..].strip_prefix('=')?.split('/').next()?.trim();
        match key {
            "BITPIX" if self.unit.is_none() => {
                let bits = value.parse::<i32>().ok()?;
                if !matches!(bits, 8 | 16 | 32 | 64 | -32 | -64) {
                    return None;
                }
                self.unit = Some(u64::from(bits.unsigned_abs() / 8))
            }
            "NAXIS" if self.axes.is_none() => {
                let axes = value.parse().ok()?;
                if axes > 999 {
                    return None;
                }
                self.axes = Some(axes)
            }
            "NAXIS" | "BITPIX" => return None,
            k if k.starts_with("NAXIS") => {
                let i = k[5..].parse::<usize>().ok()?;
                if i != self.dimensions.len() + 1 || i > self.axes? {
                    return None;
                }
                self.dimensions.push(value.parse().ok()?);
            }
            "PCOUNT" => self.pcount = Some(value.parse().ok()?),
            "GCOUNT" => self.gcount = Some(value.parse().ok()?),
            "GROUPS" => self.groups = value == "T",
            "CHECKSUM" => self.checksum = true,
            "DATASUM" => self.datasum = Some(value.trim_matches('\'').trim().parse().ok()?),
            _ => (),
        }
        Some(())
    }

    fn bytes(&self) -> Option<u64> {
        let dims = &self.dimensions;
        if dims.len() != self.axes? || (self.groups && dims.first() != Some(&0)) {
            return None;
        }
        let unit = self.unit?;
        let groups = self.gcount.unwrap_or(1);
        if groups == 0 {
            return None;
        }
        if dims.is_empty() {
            return Some(0);
        }
        let data = dims[usize::from(self.groups)..]
            .iter()
            .try_fold(1u64, |n, &d| n.checked_mul(d))?;
        data.checked_add(self.pcount.unwrap_or(0))?
            .checked_mul(groups)?
            .checked_mul(unit)
    }
}

// FITS DATASUM and CHECKSUM use big-endian 32-bit one's-complement addition.
fn add_words(mut sum: u64, bytes: &[u8]) -> u64 {
    for word in bytes.as_chunks::<4>().0 {
        sum += be32(word)
    }
    while sum > u32::MAX as u64 {
        sum = (sum & 0xffff_ffff) + (sum >> 32)
    }
    sum
}

pub(super) fn fits(v: &View<'_>) -> Probe {
    let mut pos = 0;
    let mut blocks = 65_536;
    let mut verified = true;
    loop {
        let mut h = Header::default();
        let mut sum = 0;
        let mut first = true;
        'header: loop {
            require!(blocks > 0);
            blocks -= 1;
            let buf = read::<2880>(v, pos)?;
            pos += BLOCK;
            sum = add_words(sum, &buf);
            for card in buf.as_chunks::<80>().0 {
                require!(card.iter().all(|c| (32..=126).contains(c)));
                if first {
                    first = false;
                    if pos == BLOCK {
                        require!(
                            card.starts_with(b"SIMPLE  =")
                                && card[9..].iter().find(|&&b| b != 32) == Some(&b'T')
                        );
                    } else {
                        require!(card.starts_with(b"XTENSION="));
                    }
                }
                if &card[..8] == b"END     " {
                    break 'header;
                }
                if card[8] == b'=' {
                    require!(h.card(str::from_utf8(card).unwrap()).is_some());
                }
            }
        }
        let Some(n) = h.bytes() else { return Ok(None) };
        require!(n <= LIMIT);
        let end = pos + n.div_ceil(BLOCK) * BLOCK;
        require!(end <= LIMIT);
        if end > v.len() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if h.checksum || h.datasum.is_some() {
            let mut data = 0;
            let mut buf = vec![0; 64 << 10];
            while pos < end {
                let n = (end - pos).min(buf.len() as u64) as usize;
                v.read_at(pos, &mut buf[..n])?;
                data = add_words(data, &buf[..n]);
                pos += n as u64;
            }
            require!(h.datasum.is_none_or(|d| d as u64 == data));
            if h.checksum {
                require!(add_words(sum, &(data as u32).to_be_bytes()) == 0xffff_ffff);
            }
        }
        verified &= h.checksum;
        pos = end;
        if pos + 9 > v.len() || read::<9>(v, pos)? != *b"XTENSION=" {
            return extent(
                v,
                "fits",
                pos,
                if verified {
                    Integrity::Checksum
                } else {
                    Integrity::Structural
                },
            );
        }
    }
}
