//! Walk the sequential layout emitted by GIMP. Validate every pointer
//! against the running offset, including the dummy levels after the tiles.
use super::*;
use flate2::{Decompress, FlushDecompress, Status};

const LIMIT: u64 = 1 << 30;

struct Reader<'a, 'b> {
    v: &'a View<'b>,
    p: u64,
    wide: bool,
    sample_bytes: u64,
    compression: u8,
    // Shared limits across layers, channels, masks and tiles.
    records: u64,
    decoded: u64,
    input: Vec<u8>,
    output: Vec<u8>,
}

pub(super) fn file(v: &View<'_>) -> End {
    let head = read::<26>(v, 0)?;
    require!(
        &head[..9] == b"gimp xcf "
            && head[13] == 0
            && be32(&head[14..]) > 0
            && be32(&head[18..]) > 0
            && be32(&head[22..]) <= 2
    );
    let version = match &head[9..13] {
        b"file" => 0,
        [b'v', b'0', a, b] if a.is_ascii_digit() && b.is_ascii_digit() => {
            (a - b'0') * 10 + (b - b'0')
        }
        _ => return Ok(None),
    };
    require!(version <= 17);
    let sample_bytes = if version < 4 {
        1
    } else {
        let precision = be32(&read::<4>(v, 26)?);
        match (version, precision) {
            (4, 0) => 1,
            (4, 1 | 3) => 2,
            (4, 2 | 4) => 4,
            (5.., 100 | 150 | 175) => 1,
            (5.., 200 | 250 | 275) | (5..=6, 400 | 450) | (7.., 500 | 550 | 575) => 2,
            (5.., 300 | 350 | 375) | (5..=6, 500 | 550) | (7.., 600 | 650 | 675) => 4,
            (7.., 700 | 750 | 775) => 8,
            _ => return Ok(None),
        }
    };
    let mut r = Reader {
        v,
        p: if version >= 4 { 30 } else { 26 },
        wide: version >= 11,
        sample_bytes,
        compression: 0,
        records: 1_000_000,
        decoded: 512 << 20,
        input: Vec::new(),
        output: Vec::new(),
    };
    require!(r.properties(true)?.is_some());
    let mut objects = Vec::new();
    for layer in [true, false] {
        loop {
            let p = r.ptr()?;
            if p == 0 {
                break;
            }
            require!(objects.len() < 16384);
            objects.push((p, layer));
        }
    }
    require!(!objects.is_empty());
    for (p, layer) in objects {
        require!(r.p == p && r.object(layer)?.is_some());
    }
    require!(r.p <= v.len().min(LIMIT));
    Ok(Some(r.p))
}

impl Reader<'_, '_> {
    fn word(&mut self) -> io::Result<u64> {
        let n = be32(&read::<4>(self.v, self.p)?);
        self.p += 4;
        Ok(n)
    }

    fn ptr(&mut self) -> io::Result<u64> {
        if !self.wide {
            return self.word();
        }
        let n = u64::from_be_bytes(read::<8>(self.v, self.p)?);
        self.p += 8;
        Ok(n)
    }

    fn properties(&mut self, image: bool) -> End {
        let mut compression = false;
        while self.records > 0 && self.p < LIMIT {
            self.records -= 1;
            let tag = self.word()?;
            let n = self.word()?;
            match tag {
                0 => {
                    require!(n == 0);
                    return Ok(Some(self.p));
                }
                17 => {
                    require!(image && !compression && n == 1);
                    self.compression = read::<1>(self.v, self.p)?[0];
                    require!(self.compression <= 2);
                    compression = true;
                }
                _ => {}
            }
            self.p += n;
        }
        Ok(None)
    }

    fn object(&mut self, layer: bool) -> End {
        let width = self.word()?;
        let height = self.word()?;
        require!((1..=524288).contains(&width) && (1..=524288).contains(&height));
        let channels = if layer {
            match self.word()? {
                0 => 3,
                1 => 4,
                2 | 4 => 1,
                3 | 5 => 2,
                _ => return Ok(None),
            }
        } else {
            1
        };
        let name = self.word()?;
        require!(name <= 1 << 20);
        self.p += name;
        require!(name == 0 || read::<1>(self.v, self.p - 1)? == [0]);
        require!(self.properties(false)?.is_some());
        let hierarchy = self.ptr()?;
        let mask = if layer { self.ptr()? } else { 0 };
        // GIMP 3 can include an empty list of effects after these pointers.
        let stride = if self.wide { 8 } else { 4 };
        if self.p + stride == hierarchy {
            require!(self.ptr()? == 0);
        }
        require!(hierarchy == self.p && self.word()? == width && self.word()? == height);
        let bpp = self.word()?;
        require!(bpp == channels * self.sample_bytes);
        let mut levels = Vec::new();
        loop {
            let level = self.ptr()?;
            if level == 0 {
                break;
            }
            require!(levels.len() < 16);
            levels.push(level);
        }
        require!(levels.first() == Some(&self.p));
        require!(self.word()? == width && self.word()? == height);
        let columns = width.div_ceil(64);
        let count = columns * height.div_ceil(64);
        require!(count <= self.records && width * height * bpp <= self.decoded);
        self.records -= count;
        self.decoded -= width * height * bpp;
        let table = self.p;
        self.p += stride * count;
        require!(self.ptr()? == 0);
        let mut tile_start = self.p;
        self.p = table;
        for i in 0..count {
            require!(self.ptr()? == tile_start);
            let table_pos = self.p;
            let next = if i + 1 < count {
                self.ptr()?
            } else {
                levels.get(1).copied().unwrap_or(self.v.len().min(LIMIT))
            };
            require!(tile_start < next && next <= self.v.len().min(LIMIT));
            let w = 64.min(width - 64 * (i % columns));
            let h = 64.min(height - 64 * (i / columns));
            let Some(end) = self.tile(tile_start, next, w * h, bpp)? else {
                return Ok(None);
            };
            tile_start = end;
            self.p = table_pos;
        }
        self.p = tile_start;
        for (i, level) in levels.into_iter().enumerate().skip(1) {
            // The dummy level terminator is always 32 bits, even in v011+.
            require!(
                self.p == level
                    && self.word()? == width >> i
                    && self.word()? == height >> i
                    && self.word()? == 0
            );
        }
        if mask != 0 {
            require!(self.p == mask && self.object(false)?.is_some());
        }
        Ok(Some(self.p))
    }

    fn tile(&mut self, start: u64, limit: u64, pixels: u64, bpp: u64) -> End {
        let bytes = pixels * bpp;
        if self.compression == 0 {
            require!(start + bytes <= limit);
            return Ok(Some(start + bytes));
        }
        let max = (limit - start).min(6144 * bpp);
        self.input.resize(max as usize, 0);
        self.v.read_at(start, &mut self.input)?;
        let size = if self.compression == 1 {
            let Some(n) = rle(&self.input, pixels as usize, bpp) else {
                return Ok(None);
            };
            n as u64
        } else {
            self.output.resize(bytes as usize + 1, 0);
            let mut z = Decompress::new(true);
            require!(
                matches!(
                    z.decompress(&self.input, &mut self.output, FlushDecompress::Finish),
                    Ok(Status::StreamEnd)
                ) && z.total_out() == bytes
            );
            z.total_in()
        };
        Ok(Some(start + size))
    }
}

fn rle(data: &[u8], pixels: usize, bpp: u64) -> Option<usize> {
    let mut p = 0;
    for _ in 0..bpp {
        let mut left = pixels;
        while left > 0 {
            let op = usize::from(*data.get(p)?);
            p += 1;
            let run = match op {
                127 | 128 => {
                    let n = be16(data.get(p..p + 2)?) as usize;
                    p += 2;
                    n
                }
                0..=126 => op + 1,
                _ => 256 - op,
            };
            if run == 0 || run > left {
                return None;
            }
            left -= run;
            p += if op < 128 { 1 } else { run };
        }
    }
    (p <= data.len()).then_some(p)
}
