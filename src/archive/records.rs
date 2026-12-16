use super::*;
use std::io::{BufReader, Read, Seek};

struct Reader<'a> {
    file: BufReader<View<'a>>,
    pos: u64,
    remaining: usize,
}
impl<'a> Reader<'a> {
    fn new(v: &View<'a>, pos: u64) -> Result<Self> {
        let mut file = BufReader::new(v.clone());
        file.seek(io::SeekFrom::Start(pos))?;
        Ok(Self {
            file,
            pos,
            remaining: 2_000_000,
        })
    }
    fn take<const N: usize>(&mut self) -> Result<[u8; N]> {
        self.remaining = self.remaining.checked_sub(1).ok_or(Failure::Reject)?;
        let mut data = [0; N];
        self.file.read_exact(&mut data)?;
        self.pos += N as u64;
        Ok(data)
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.take::<1>()?[0])
    }
    fn short(&mut self) -> Result<u64> {
        Ok(be16(&self.take::<2>()?))
    }
    fn long(&mut self) -> Result<u64> {
        Ok(be32(&self.take::<4>()?))
    }
    fn skip(&mut self, n: u64) -> Result<()> {
        self.pos = self.pos.checked_add(n).ok_or(Failure::Reject)?;
        within(self.file.get_ref(), self.pos)?;
        self.file
            .seek_relative(i64::try_from(n).map_err(|_| Failure::Reject)?)?;
        Ok(())
    }
    fn utf(&mut self) -> Result<()> {
        let n = self.short()?;
        self.skip(n)
    }
    fn blob(&mut self) -> Result<()> {
        let n = self.long()?;
        self.skip(n)
    }
    fn attributes(&mut self) -> Result<()> {
        for _ in 0..self.short()? {
            self.skip(2)?;
            self.blob()?;
        }
        Ok(())
    }
}

// JVMS 4.1 and 4.4. Long and double constants each occupy two slots.
pub(super) fn class(v: &View<'_>) -> Result<u64> {
    let mut r = Reader::new(v, 6)?;
    require((45..=100).contains(&r.short()?))?;
    let count = r.short()?;
    require(count > 0)?;
    let mut slot = 1;
    while slot < count {
        match r.byte()? {
            1 => r.utf()?,
            3 | 4 | 9..=12 | 17 | 18 => r.skip(4)?,
            5 | 6 => {
                r.skip(8)?;
                slot += 1;
            }
            7 | 8 | 16 | 19 | 20 => r.skip(2)?,
            15 => r.skip(3)?,
            _ => return Err(Failure::Reject),
        }
        slot += 1;
    }
    require(slot == count)?;
    r.skip(2)?;
    require((1..count).contains(&r.short()?) && r.short()? < count)?;
    let interfaces = r.short()?;
    r.skip(2 * interfaces)?;
    for _ in 0..2 {
        for _ in 0..r.short()? {
            r.skip(6)?;
            r.attributes()?;
        }
    }
    r.attributes()?;
    Ok(r.pos)
}

pub(super) fn jks(v: &View<'_>) -> Result<u64> {
    let mut r = Reader::new(v, 8)?;
    let n = r.long()?;
    require((1..=65536).contains(&n))?;
    for _ in 0..n {
        let kind = r.long()?;
        require(matches!(kind, 1 | 2))?;
        r.utf()?;
        r.skip(8)?;
        let certs = if kind == 1 {
            r.blob()?;
            r.long()?
        } else {
            1
        };
        require(certs <= 65536)?;
        for _ in 0..certs {
            r.utf()?;
            r.blob()?;
        }
    }
    Ok(r.pos + 20) // SHA-1 trailer, verification would require a password
}

fn decimal(r: &mut Reader<'_>, first: u8, delim: u8) -> Result<u64> {
    require(first.is_ascii_digit())?;
    let mut n = (first - b'0') as u64;
    loop {
        let ch = r.byte()?;
        if ch == delim {
            return Ok(n);
        }
        require(first != b'0' && ch.is_ascii_digit())?;
        n = n
            .checked_mul(10)
            .and_then(|x| x.checked_add((ch - b'0') as u64))
            .ok_or(Failure::Reject)?;
    }
}

fn value(r: &mut Reader<'_>, token: u8, depth: u8) -> Result<()> {
    require(depth < 64)?;
    match token {
        b'i' => {
            let mut ch = r.byte()?;
            if ch == b'-' {
                ch = r.byte()?;
                require(ch != b'0')?;
            }
            decimal(r, ch, b'e')?;
        }
        b'l' | b'd' => loop {
            let mut ch = r.byte()?;
            if ch == b'e' {
                break;
            }
            if token == b'd' {
                let len = decimal(r, ch, b':')?;
                r.skip(len)?;
                ch = r.byte()?;
            }
            value(r, ch, depth + 1)?;
        },
        _ => {
            let len = decimal(r, token, b':')?;
            r.skip(len)?;
        }
    }
    Ok(())
}

pub(super) fn torrent(v: &View<'_>) -> Result<u64> {
    require(read::<1>(v, 11)?[0].is_ascii_digit())?;
    let mut r = Reader::new(v, 1)?;
    value(&mut r, b'd', 0)?;
    Ok(r.pos)
}

fn run(r: &mut Reader<'_>, nibble: u8) -> Result<u64> {
    let mut n = nibble as u64;
    if nibble == 15 {
        loop {
            let next = r.byte()?;
            n += next as u64;
            if next < 255 {
                break;
            }
        }
    }
    Ok(n)
}

// Walk raw LZ4 sequences. The Mozilla header gives the *output* size,
// so using it as an on-disk byte count can include unrelated data.
pub(super) fn moz_lz4(v: &View<'_>) -> Result<u64> {
    let length = le32(&read::<4>(v, 8)?);
    require((1..=0x7fff_ffff).contains(&length))?;
    let mut r = Reader::new(v, 12)?;
    let mut produced = 0;
    loop {
        let token = r.byte()?;
        let literals = run(&mut r, token >> 4)?;
        produced += literals;
        require(produced <= length)?;
        r.skip(literals)?;
        if produced == length {
            return Ok(r.pos);
        }
        let distance = le16(&r.take::<2>()?);
        require((1..=produced).contains(&distance))?;
        produced += 4 + run(&mut r, token & 15)?;
        require(produced < length)?;
    }
}

pub(super) fn plist(v: &View<'_>) -> Result<Extent> {
    let marker = read::<1>(v, 8)?[0];
    require(matches!(marker,0|8|9|15|0x10..=0x14|0x22|0x23|0x33|0x40..=0x8f|0xa0..=0xdf))?;
    within(v, 42)?;
    // A binary plist trailer describes the preceding offset table.
    let size = compression::search(v, 10, 16 << 20, 32, |base, data| {
        for (i, t) in data.windows(32).enumerate() {
            if !matches!(t[6], 1 | 2 | 4 | 8) || !matches!(t[7], 1 | 2 | 4 | 8) || t[..5] != [0; 5]
            {
                continue;
            }
            let count = be64(&t[8..]);
            let top = be64(&t[16..]);
            let table = be64(&t[24..]);
            let pos = base + i as u64;
            if top >= count
                || table < 9
                || table >= pos
                || count > table - 8
                || count * t[6] as u64 != pos - table
            {
                continue;
            }
            let mut root = [0; 8];
            v.read_at(table + top * t[6] as u64, &mut root[8 - t[6] as usize..])?;
            if (8..table).contains(&be64(&root)) {
                return Ok(Some(pos + 32));
            }
        }
        Ok(None)
    })?;
    match size {
        Some(n) => structural("plist", v, n),
        None if v.len() > 16 << 20 => estimate("plist", v, 42),
        None => Err(Failure::Reject),
    }
}
