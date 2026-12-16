//! Microsoft Compound File Binary Format (MS-CFB), versions 3 and 4.
//! File size is inferred from the highest allocated sector. Unallocated
//! padding after the last sector cannot be distinguished from free space.
use super::*;
use std::collections::HashSet;

const FREE: u32 = 0xffff_ffff;
const END: u32 = 0xffff_fffe;
const FAT: u32 = 0xffff_fffd;
const DIFAT: u32 = 0xffff_fffc;
const MAX_ENTRIES: usize = 4_194_304;

fn id(b: &[u8]) -> u32 {
    u32::from_le_bytes(b[..4].try_into().unwrap())
}
fn ids(b: &[u8]) -> impl Iterator<Item = u32> + '_ {
    b.as_chunks::<4>().0.iter().map(|w| id(w))
}

// Mark a sector consumed as we follow it. Revisiting a sector in the same
// chain (a loop) or through an alias in another chain is invalid.
fn claim(table: &mut [u32], sector: u32) -> Option<u32> {
    let next = table.get_mut(sector as usize)?;
    if *next == FREE || *next == FAT || *next == DIFAT {
        return None;
    }
    Some(std::mem::replace(next, FREE))
}

fn chain(
    table: &mut [u32],
    mut sector: u32,
    count: u64,
    mut record: Option<&mut Vec<u32>>,
) -> bool {
    if count > table.len() as u64 {
        return false;
    }
    for _ in 0..count {
        let Some(next) = claim(table, sector) else {
            return false;
        };
        if let Some(chain) = &mut record {
            chain.push(sector);
        }
        sector = next;
    }
    sector == END
}

fn kind(name: &str) -> Option<&'static str> {
    match name {
        "WordDocument" => Some("doc"),
        "Workbook" | "Book" => Some("xls"),
        "PowerPoint Document" => Some("ppt"),
        "VisioDocument" => Some("vsd"),
        "__properties_version1.0" | "__nameid_version1.0" => Some("msg"),
        "StarWriterDocument" => Some("sdw"),
        "StarCalcDocument" => Some("sdc"),
        "StarDrawDocument" | "StarDrawDocument3" => Some("sda"),
        // Exact directory markers from file_doc.c entry2ext. Never
        // interpolate an untrusted name into a destination suffix.
        "Scene" => Some("max"),
        "Licom" => Some("amb"),
        "UG_PART" => Some("prt"),
        "PageMaker" => Some("p65"),
        "JNBVersion" => Some("jnb"),
        "RSeStorage" => Some("ipt"),
        "ImagesStore" => Some("albm"),
        "ApproachDoc" => Some("apr"),
        "WksSSWorkBook" => Some("xlr"),
        "swXmlContents" | "ISolidWorksInformation" => Some("sldprt"),
        "manifest.camxml" => Some("camrec"),
        "RevitPreview4.0" => Some("rvt"),
        "file_COMPANY_FILE" => Some("qbb"),
        "NativeContent_MAIN" => Some("qpw"),
        "\x05WilcomDesignInformationDDD" => Some("emb"),
        _ => None,
    }
}

pub(super) fn compound(v: &View<'_>) -> Probe {
    inspect(v, None)
}

// Metadata uses the same chain validation as the carver. Collect only
// sector numbers, and defer reading the selected stream until validation
// has succeeded. Ordinary format probes never allocate this index.
#[derive(Default)]
struct Summary {
    sector: usize,
    root_child: u32,
    siblings: Vec<Option<[u32; 2]>>,
    entry: Option<u32>,
    mini_storage: Vec<u32>,
    mini_len: u64,
    blocks: Vec<u32>,
    length: usize,
}

impl Summary {
    // Only direct children of Root Entry qualify. Following child links
    // on other storages could pick the title of an embedded document.
    fn in_root(&self) -> bool {
        let Some(wanted) = self.entry else {
            return false;
        };
        let mut pending = vec![self.root_child];
        let mut visited = HashSet::new();
        while let Some(sid) = pending.pop() {
            if sid == FREE {
                continue;
            }
            let Some(Some(pair)) = self.siblings.get(sid as usize) else {
                return false;
            };
            if !visited.insert(sid) {
                return false;
            }
            pending.extend(pair);
        }
        visited.contains(&wanted)
    }

    fn read(&self, v: &View<'_>) -> io::Result<Option<Vec<u8>>> {
        require!(self.in_root());
        let mini = self.length < 4096;
        let unit = if mini { 64 } else { self.sector };
        let mut data = vec![0; self.length];
        for (&block, dst) in self.blocks.iter().zip(data.chunks_mut(unit)) {
            let (page, within) = if mini {
                let pos = u64::from(block) * 64;
                require!(pos + dst.len() as u64 <= self.mini_len);
                let Some(&page) = self.mini_storage.get(pos as usize / self.sector) else {
                    return Ok(None);
                };
                (page, pos % self.sector as u64)
            } else {
                (block, 0)
            };
            let offset = (u64::from(page) + 1) * self.sector as u64 + within;
            v.read_at(offset, dst)?;
        }
        Ok(Some(data))
    }
}

pub(crate) fn summary_information(v: &View<'_>) -> io::Result<Option<Vec<u8>>> {
    let mut summary = Summary::default();
    match inspect(v, Some(&mut summary)) {
        Ok(Some(_)) => summary.read(v),
        Ok(None) => Ok(None),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
        Err(e) => Err(e),
    }
}

fn inspect(v: &View<'_>, mut summary: Option<&mut Summary>) -> Probe {
    let h = read::<512>(v, 0)?;
    require!(h[28..30] == [254, 255] && le16(&h[32..]) == 6 && le32(&h[56..]) == 4096);
    let sector_size = match (le16(&h[26..]), le16(&h[30..])) {
        (3, 9) if le32(&h[40..]) == 0 => 512usize,
        (4, 12) => 4096,
        _ => return Ok(None),
    };
    let bytes = sector_size as u64;
    let words = sector_size / 4;
    let offset = |s: u32| (u64::from(s) + 1) * bytes;
    let sectors = le32(&h[44..]) as usize;
    require!((1..=MAX_ENTRIES / words).contains(&sectors));
    let capacity = sectors * words;
    if let Some(index) = &mut summary {
        index.sector = sector_size;
        require!(capacity <= (1 << 20));
    }
    let extra = sectors.saturating_sub(109).div_ceil(words - 1);
    require!(le32(&h[72..]) == extra as u64);
    let mut blocks: Vec<_> = ids(&h[76..]).take(sectors).collect();
    let mut special = HashSet::new();
    let mut buf = vec![0; sector_size];
    let mut s = id(&h[68..]);
    for _ in 0..extra {
        require!((s as usize) < capacity && special.insert(s));
        v.read_at(offset(s), &mut buf)?;
        blocks.extend(ids(&buf[..sector_size - 4]).take(sectors - blocks.len()));
        s = id(&buf[sector_size - 4..]);
    }
    require!(s == END && blocks.len() == sectors);
    let mut fat = Vec::new();
    for &s in &blocks {
        require!((s as usize) < capacity && special.insert(s));
        v.read_at(offset(s), &mut buf)?;
        fat.extend(ids(&buf));
    }
    let mut highest = 0;
    for (i, &next) in fat.iter().enumerate() {
        if next == FREE {
            continue;
        }
        require!(
            next == END
                || (next as usize) < capacity
                || (matches!(next, FAT | DIFAT) && special.contains(&(i as u32)))
        );
        highest = i;
    }
    for s in blocks {
        require!(fat[s as usize] == FAT);
        special.remove(&s);
    }
    for s in special {
        require!(fat[s as usize] == DIFAT);
    }
    let mut mini = Vec::new();
    let count = le32(&h[64..]) as usize;
    require!(count <= MAX_ENTRIES / words);
    require!(summary.is_none() || count * sector_size <= (1 << 20));
    let mut s = id(&h[60..]);
    for _ in 0..count {
        let Some(next) = claim(&mut fat, s) else {
            return Ok(None);
        };
        v.read_at(offset(s), &mut buf)?;
        mini.extend(ids(&buf));
        s = next;
    }
    require!(s == END);
    let mut s = id(&h[48..]);
    let mut dirs = 0;
    let mut streams = 0;
    let mut ext = None;
    let mut storage_hint = None;
    while s != END {
        require!(dirs < 1_048_576 / (sector_size / 128));
        let Some(next) = claim(&mut fat, s) else {
            return Ok(None);
        };
        v.read_at(offset(s), &mut buf)?;
        if let Some(index) = &mut summary {
            require!(dirs * sector_size < (1 << 20));
            index.siblings.extend(
                buf.as_chunks::<128>()
                    .0
                    .iter()
                    .map(|d| matches!(d[66], 1 | 2).then(|| [id(&d[68..]), id(&d[72..])])),
            );
        }
        for (i, d) in buf.as_chunks::<128>().0.iter().enumerate() {
            let root = dirs == 0 && i == 0;
            if !root && d[66] == 0 {
                continue;
            }
            require!(if root {
                d[66] == 5
            } else {
                matches!(d[66], 1 | 2)
            });
            let size = le16(&d[64..]) as usize;
            require!(
                (4..=64).contains(&size) && size.is_multiple_of(2) && d[size - 2..size] == [0; 2]
            );
            let text: Vec<_> = d[..size - 2]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|w| le16(w) as u16)
                .collect();
            let Ok(name) = String::from_utf16(&text) else {
                return Ok(None);
            };
            if d[66] == 1 {
                storage_hint = storage_hint.or_else(|| kind(&name));
                continue;
            }
            let start = id(&d[116..]);
            let len = if sector_size == 512 {
                le32(&d[120..])
            } else {
                le64(&d[120..])
            };
            if root {
                require!(name == "Root Entry");
                mini.truncate(len.div_ceil(64).min(mini.len() as u64) as usize);
            } else if len > 0 {
                streams += 1;
                ext = ext.or_else(|| kind(&name));
            }
            let mut record = None;
            if let Some(index) = &mut summary {
                if root {
                    index.root_child = id(&d[76..]);
                    index.mini_len = len;
                    if len <= (1 << 20) {
                        record = Some(&mut index.mini_storage);
                    }
                } else if name == "\x05SummaryInformation" {
                    require!(index.entry.is_none() && (48..=1 << 20).contains(&len));
                    index.entry = Some((dirs * (sector_size / 128) + i) as u32);
                    index.length = len as usize;
                    record = Some(&mut index.blocks);
                }
            }
            if root || len >= 4096 {
                require!(chain(&mut fat, start, len.div_ceil(bytes), record));
            } else if len != 0 {
                require!(chain(&mut mini, start, len.div_ceil(64), record));
            }
        }
        dirs += 1;
        s = next;
    }
    require!(streams > 0 && (sector_size == 512 || dirs as u64 == le32(&h[40..])));
    require!(fat.iter().all(|&x| matches!(x, FREE | FAT | DIFAT)));
    found(
        v,
        ext.or(storage_hint).unwrap_or("ole"),
        (highest as u64 + 2) * bytes,
    )
}
