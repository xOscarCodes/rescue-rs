//! Directory decoders. A name can cross a cluster or even an extent boundary.
use super::{Format, Run, View, io, u16_at, u32_at, u64_at};

pub(super) struct Record {
    pub at: u64,
    pub name: String,
    pub first: u64,
    pub size: u64,
    pub initialized: u64,
    pub deleted: bool,
    pub directory: bool,
    pub contiguous: bool,
}

type Slot = (u64, [u8; 32]);

pub(super) struct Slots {
    runs: std::vec::IntoIter<Run>,
    next: Run,
    block: Vec<u8>,
    start: u64,
    pos: usize,
    end: usize,
    done: bool,
    pending: Option<Slot>,
}

impl Slots {
    pub fn new(runs: Vec<Run>) -> Self {
        Self {
            runs: runs.into_iter(),
            next: Run { at: 0, len: 0 },
            block: vec![0; 8192],
            start: 0,
            pos: 0,
            end: 0,
            done: false,
            pending: None,
        }
    }

    pub fn read(&mut self, image: &View<'_>) -> io::Result<Option<Slot>> {
        if self.done {
            return Ok(None);
        }
        if let Some(slot) = self.pending.take() {
            return Ok(Some(slot));
        }
        if self.pos == self.end {
            if self.next.len == 0 {
                let Some(run) = self.runs.next() else {
                    return Ok(None);
                };
                self.next = run;
            }
            self.pos = 0;
            self.start = self.next.at;
            let len = self.next.len.min(self.block.len() as u64);
            self.end = len as usize;
            image.read_at(self.start, &mut self.block[..self.end])?;
            self.next.at += len;
            self.next.len -= len;
        }
        if self.block[self.pos] == 0 {
            self.done = true;
            return Ok(None);
        }
        let pos = self.pos;
        self.pos += 32;
        Ok(Some((
            self.start + pos as u64,
            self.block[pos..self.pos].try_into().unwrap(),
        )))
    }

    pub fn record(&mut self, image: &View<'_>, kind: Format) -> io::Result<Option<Record>> {
        if kind == Format::Exfat {
            return self.exfat_record(image);
        }
        let mut long = Vec::new();
        while let Some((at, e)) = self.read(image)? {
            if e[11] == 0x0f {
                // New sequence, or a deleted sequence with a different checksum.
                if e[0] & 0x40 != 0 && e[0] != 0xe5
                    || long.last().is_some_and(|prev: &[u8; 32]| prev[13] != e[13])
                {
                    long.clear();
                }
                if long.len() <= 20 {
                    long.push(e);
                }
                continue;
            }
            // Volume labels, reserved attributes, dot and dot-dot.
            if e[11] & 0xc8 != 0 || e[0] == b'.' || e[0] < 0x20 && e[0] != 5 {
                long.clear();
                continue;
            }
            let name = long_name(&long, &e).unwrap_or_else(|| short_name(&e));
            let size = u32_at(&e, 28);
            return Ok(Some(Record {
                at,
                name: display(name),
                first: fat_cluster(&e, kind),
                size,
                initialized: size,
                deleted: e[0] == 0xe5,
                directory: e[11] & 0x10 != 0,
                contiguous: false,
            }));
        }
        Ok(None)
    }

    fn exfat_record(&mut self, image: &View<'_>) -> io::Result<Option<Record>> {
        'search: while let Some((at, primary)) = self.read(image)? {
            if !matches!(primary[0], 0x85 | 0x05) || primary[1] < 2 {
                continue;
            }
            let mut set = vec![primary];
            for _ in 0..primary[1] {
                let Some((pos, next)) = self.read(image)? else {
                    return Ok(None);
                };
                if next[0] & 0x40 == 0 {
                    // A damaged count must not consume the next primary record.
                    self.pending = Some((pos, next));
                    continue 'search;
                }
                set.push(next);
            }
            if let Some(file) = exfat_set(at, &set) {
                return Ok(Some(file));
            }
        }
        Ok(None)
    }
}

fn display(name: String) -> String {
    if matches!(name.as_str(), "" | "." | "..") {
        return "_".into();
    }
    name.chars()
        .map(|ch| {
            if ch.is_control()
                || matches!(ch, '/' | '\\' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            {
                '_'
            } else {
                ch
            }
        })
        .collect()
}

pub(super) fn fat_cluster(e: &[u8], kind: Format) -> u64 {
    let low = u16_at(e, 26);
    if kind == Format::Fat32 {
        low | ((u16_at(e, 20) & 0xfff) << 16)
    } else {
        low
    }
}

fn short_name(e: &[u8; 32]) -> String {
    // There is no reliable code page indicator in FAT's BPB.
    const CP437: &str = concat!(
        "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒ",
        "áíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐",
        "└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀",
        "αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}",
    );
    let mut short = *e;
    short[0] = match e[0] {
        0xe5 => b'_',
        0x05 => 0xe5,
        b => b,
    };
    let field = |bytes: &[u8], mask| {
        bytes
            .trim_ascii_end()
            .iter()
            .map(|&b| {
                if b >= 128 {
                    CP437.chars().nth(usize::from(b - 128)).unwrap_or('_')
                } else if e[12] & mask != 0 {
                    b.to_ascii_lowercase() as char
                } else {
                    b as char
                }
            })
            .collect::<String>()
    };
    let mut name = field(&short[..8], 8);
    let ext = field(&short[8..11], 16);
    if !ext.is_empty() {
        name.push('.');
        name.push_str(&ext);
    }
    name
}

fn long_name(slots: &[[u8; 32]], short: &[u8; 32]) -> Option<String> {
    if !(1..=20).contains(&slots.len()) {
        return None;
    }
    let deleted = short[0] == 0xe5;
    let checksum = slots[0][13];
    if !deleted
        && short[..11]
            .iter()
            .fold(0u8, |sum, &b| sum.rotate_right(1).wrapping_add(b))
            != checksum
    {
        return None;
    }
    let mut units = Vec::with_capacity(slots.len() * 13);
    for (i, slot) in slots.iter().rev().enumerate() {
        // Deletion normally overwrites all ordinals with 0xe5.
        let last = i + 1 == slots.len();
        let ordinal = if deleted {
            0xe5
        } else {
            (i + 1) as u8 | if last { 0x40 } else { 0 }
        };
        if slot[0] != ordinal || slot[12] != 0 || slot[13] != checksum || u16_at(slot, 26) != 0 {
            return None;
        }
        for p in [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30] {
            units.push(u16_at(slot, p) as u16);
        }
    }
    if let Some(n) = units.iter().position(|&w| w == 0) {
        if units[n..].iter().any(|&w| !matches!(w, 0 | 0xffff)) {
            return None;
        }
        units.truncate(n);
    }
    if !(1..=255).contains(&units.len()) || units.contains(&0xffff) {
        return None;
    }
    String::from_utf16(&units).ok()
}

fn exfat_set(at: u64, set: &[[u8; 32]]) -> Option<Record> {
    let primary = &set[0];
    let stream = &set[1];
    let active = primary[0] & 0x80;
    let length = usize::from(stream[3]);
    let names = length.div_ceil(15);
    if stream[0] != active | 0x40
        || stream[1] & !3 != 0
        || length == 0
        || names > set.len() - 2
        || set[2..2 + names].iter().any(|e| e[0] != active | 0x41)
        || set[2 + names..]
            .iter()
            .any(|e| e[0] & 0xe0 != active | 0x60)
    {
        return None;
    }
    // A normal exFAT delete clears InUse on each slot, leaving the old checksum.
    let mut sum = 0u16;
    for (i, &b) in set.iter().flatten().enumerate() {
        if !matches!(i, 2 | 3) {
            let original = if i % 32 == 0 { b | 0x80 } else { b };
            sum = sum.rotate_right(1).wrapping_add(u16::from(original));
        }
    }
    if u64::from(sum) != u16_at(primary, 2) {
        return None;
    }
    let units: Vec<_> = set[2..2 + names]
        .iter()
        .flat_map(|e| {
            e[2..]
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes)
        })
        .take(length)
        .collect();
    if units.contains(&0) {
        return None;
    }
    Some(Record {
        at,
        name: display(String::from_utf16_lossy(&units)),
        first: u32_at(stream, 20),
        size: u64_at(stream, 24),
        initialized: u64_at(stream, 8),
        contiguous: stream[1] & 2 != 0,
        deleted: active == 0,
        directory: primary[4] & 0x10 != 0,
    })
}
