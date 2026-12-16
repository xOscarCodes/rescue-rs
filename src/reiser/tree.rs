//! Walk the entire formatted tree in key order. A directory item can precede
//! or follow its targets. Index the short keys before resolving visible links.
use super::{Cancel, Entry, Volume, bad, check_cancel, filesystem, le16, le32, le64, unsupported};
use std::{
    collections::{HashMap, HashSet},
    io,
};

const ROOT: u64 = (1 << 32) | 2;
const BAD_BLOCKS: u64 = (1 << 32) | u32::MAX as u64;
const DIRECTORY: u16 = 0x4000;
const REGULAR: u16 = 0x8000;
const SYMLINK: u16 = 0xa000;
const HEADER: usize = 24;
// Match the ext reader's bound on materializing sparse content.
const MAX_EXPORT: u64 = 64 << 30;

fn id(b: &[u8]) -> u64 {
    (u64::from(le32(b, 0)) << 32) | u64::from(le32(b, 4))
}

#[derive(PartialEq)]
enum Kind {
    Stat,
    Directory,
    Direct,
    Indirect,
}

fn key(h: &[u8]) -> io::Result<(Kind, u64, bool)> {
    let new = match le16(h, 22) & 0xfff {
        0 => false,
        1 => true,
        _ => return Err(bad("unknown ReiserFS key version")),
    };
    let (kind, offset) = if new {
        let packed = le64(h, 8);
        let kind = match packed >> 60 {
            0 => Kind::Stat,
            1 => Kind::Indirect,
            2 => Kind::Direct,
            3 => Kind::Directory,
            _ => return Err(bad("unknown ReiserFS v2 key type")),
        };
        (kind, packed & ((1 << 60) - 1))
    } else {
        let kind = match le32(h, 12) {
            0 => Kind::Stat,
            0xfffffffe => Kind::Indirect,
            0xffffffff => Kind::Direct,
            500 => Kind::Directory,
            _ => return Err(bad("unknown ReiserFS v1 key type")),
        };
        (kind, u64::from(le32(h, 8)))
    };
    if (kind == Kind::Stat) != (offset == 0) {
        return Err(bad("invalid ReiserFS item offset"));
    }
    Ok((kind, offset, new))
}

struct Object {
    mode: u16,
    size: u64,
    covered: u64,
    direct: bool,
    last_hash: u32,
    children: Vec<(u64, String)>,
}

pub(super) struct Run {
    pub(super) pos: Option<u64>,
    pub(super) len: u64,
}

#[derive(Default)]
pub(super) struct Catalog {
    objects: HashMap<u64, Object>,
    target: Option<u64>,
    pub(super) selected: Vec<Run>,
    previous: Option<(u64, u64)>,
    nodes: usize,
    links: usize,
    names: usize,
    pointers: usize,
}

impl Volume<'_> {
    pub(super) fn catalog(&mut self, target: Option<u64>) -> io::Result<Catalog> {
        let mut c = Catalog {
            target,
            ..Catalog::default()
        };
        self.node(&mut c, self.root, self.level, None)?;
        if !c
            .objects
            .get(&ROOT)
            .is_some_and(|r| r.mode == DIRECTORY && r.last_hash >= 2)
        {
            return Err(bad("missing ReiserFS root directory"));
        }
        Ok(c)
    }

    // Height is bounded by the superblock and decreases on every descent.
    // Delimiters must be copies of the leftmost key in the right subtree.
    fn node(
        &mut self,
        c: &mut Catalog,
        block: u32,
        level: u16,
        expected: Option<usize>,
    ) -> io::Result<[u8; 16]> {
        c.nodes += 1;
        if c.nodes > 2_000_000 {
            return Err(unsupported("ReiserFS tree node limit exceeded"));
        }
        let pos = self.claim(block)?;
        let mut buf = vec![0; self.bs as usize];
        self.image.read_at(pos, &mut buf)?;
        let n = usize::from(le16(&buf, 2));
        let free = usize::from(le16(&buf, 4));
        let used = (buf.len() - HEADER)
            .checked_sub(free)
            .ok_or_else(|| bad("invalid ReiserFS node free space"))?;
        if le16(&buf, 0) != level || n == 0 || expected.is_some_and(|size| used != size) {
            return Err(bad("invalid ReiserFS tree level or child size"));
        }
        if level > 1 {
            if used != n * 16 + (n + 1) * 8 {
                return Err(bad("invalid ReiserFS internal node"));
            }
            let split = HEADER + n * 16;
            let mut first = [0; 16];
            for i in 0..=n {
                let child = split + i * 8;
                let key = self.node(
                    c,
                    le32(&buf, child),
                    level - 1,
                    Some(usize::from(le16(&buf, child + 4))),
                )?;
                if i == 0 {
                    first = key;
                } else {
                    let at = HEADER + (i - 1) * 16;
                    if key != buf[at..at + 16] {
                        return Err(bad("inconsistent ReiserFS delimiter key"));
                    }
                }
            }
            return Ok(first);
        }
        let bottom = HEADER + n * 24 + free;
        let mut end = buf.len();
        if bottom > end {
            return Err(bad("ReiserFS item headers exceed leaf"));
        }
        for h in buf[HEADER..HEADER + n * 24].as_chunks::<24>().0 {
            let at = usize::from(le16(h, 20));
            let len = usize::from(le16(h, 18));
            if at < bottom || len == 0 || at + len != end {
                return Err(bad("overlapping or misplaced ReiserFS item body"));
            }
            c.item(self, h, &buf[at..end], pos + at as u64)?;
            end = at;
        }
        if end != bottom {
            return Err(bad("inconsistent ReiserFS leaf free space"));
        }
        Ok(buf[HEADER..HEADER + 16].try_into().unwrap())
    }
}

impl Catalog {
    fn item(&mut self, volume: &mut Volume<'_>, h: &[u8], body: &[u8], pos: u64) -> io::Result<()> {
        let obj = id(h);
        let (kind, offset, new) = key(h)?;
        if self.previous.is_some_and(|prev| prev >= (obj, offset)) {
            return Err(bad("unordered or duplicate ReiserFS tree key"));
        }
        self.previous = Some((obj, offset));
        if obj == BAD_BLOCKS && kind == Kind::Indirect {
            if !body.len().is_multiple_of(4) {
                return Err(bad("invalid ReiserFS bad block list"));
            }
            for p in body.as_chunks::<4>().0 {
                volume.claim(le32(p, 0))?;
            }
            return Ok(());
        }
        if kind == Kind::Stat {
            if self.objects.len() >= 1_000_000 {
                return Err(unsupported("ReiserFS object limit exceeded"));
            }
            let (size, links) = match (new, body.len()) {
                (true, 44) => (le64(body, 8), le32(body, 4)),
                (false, 32) => (u64::from(le32(body, 8)), u32::from(le16(body, 2))),
                _ => return Err(bad("invalid ReiserFS stat data")),
            };
            if links == 0 || obj >> 32 == 0 || obj as u32 == 0 {
                return Err(bad("invalid ReiserFS object or link count"));
            }
            self.objects.insert(
                obj,
                Object {
                    mode: le16(body, 0) & 0xf000,
                    size,
                    covered: 0,
                    direct: false,
                    last_hash: 0,
                    children: vec![],
                },
            );
            return Ok(());
        }
        let object = self
            .objects
            .get_mut(&obj)
            .ok_or_else(|| bad("missing ReiserFS stat data"))?;
        if kind == Kind::Directory {
            let n = usize::from(le16(h, 16));
            self.links += n;
            self.names += body.len();
            if self.links > 2_000_000 || self.names > 64 << 20 {
                return Err(unsupported("ReiserFS directory index exceeds limit"));
            }
            return object.directory(obj, offset, n, body);
        }
        if !matches!(object.mode, REGULAR | SYMLINK)
            || offset - 1 != object.covered
            || object.covered >= object.size
        {
            return Err(bad("invalid or discontinuous ReiserFS data item"));
        }
        let bs = volume.bs;
        let wanted = self.target == Some(obj) && object.size <= MAX_EXPORT;
        // Offsets are one-based. Only an explicit zero pointer means a hole.
        if kind == Kind::Indirect {
            if object.direct || !object.covered.is_multiple_of(bs) || !body.len().is_multiple_of(4)
            {
                return Err(bad("invalid ReiserFS indirect item"));
            }
            self.pointers += body.len() / 4;
            if self.pointers > 1 << 28 {
                return Err(unsupported("ReiserFS pointer limit exceeded"));
            }
            for p in body.as_chunks::<4>().0 {
                let block = le32(p, 0);
                let start = if block == 0 {
                    None
                } else {
                    Some(volume.claim(block)?)
                };
                let len = (object.size - object.covered).min(bs);
                if len == 0 {
                    return Err(bad("ReiserFS pointer after end of file"));
                }
                object.covered += len;
                if wanted {
                    push_run(&mut self.selected, start, len)?;
                }
            }
        } else {
            let left = object.size - object.covered;
            let len = body.len() as u64;
            // The final 3.6 tail can be padded to an eight-byte boundary.
            if len > left && (!new || len != left.next_multiple_of(8)) {
                return Err(bad("invalid ReiserFS packed tail length"));
            }
            object.direct = true;
            object.covered += len.min(left);
            if wanted {
                push_run(&mut self.selected, Some(pos), len.min(left))?;
            }
        }
        Ok(())
    }

    pub(super) fn walk(&self, cancel: &Cancel, mut visit: impl FnMut(Entry)) -> io::Result<()> {
        let mut seen = HashSet::from([ROOT]);
        let mut stack = vec![(ROOT, String::new(), 0usize)];
        let mut budget = 128usize << 20;
        while let Some((parent, prefix, depth)) = stack.pop() {
            check_cancel(cancel)?;
            for (id, name) in &self.objects[&parent].children {
                check_cancel(cancel)?;
                let obj = self
                    .objects
                    .get(id)
                    .ok_or_else(|| bad("dangling ReiserFS directory entry"))?;
                let path = format!("{prefix}/{name}");
                if path.len() > 4096 || depth >= 512 {
                    return Err(unsupported("ReiserFS path exceeds limit"));
                }
                budget = budget
                    .checked_sub(path.len())
                    .ok_or_else(|| unsupported("ReiserFS listing exceeds path budget"))?;
                let directory = obj.mode == DIRECTORY;
                if directory {
                    if !seen.insert(*id) || obj.last_hash < 2 {
                        return Err(bad("cyclic or incomplete ReiserFS directory"));
                    }
                    stack.push((*id, path.clone(), depth + 1));
                }
                visit(Entry {
                    id: *id,
                    path,
                    size: obj.size,
                    directory,
                    deleted: false,
                    recoverable: obj.mode == REGULAR
                        && obj.covered == obj.size
                        && obj.size <= MAX_EXPORT,
                });
            }
        }
        Ok(())
    }
}

fn push_run(runs: &mut Vec<Run>, pos: Option<u64>, len: u64) -> io::Result<()> {
    if let Some(last) = runs.last_mut()
        && last.pos.map(|p| p + last.len) == pos
    {
        last.len += len;
        return Ok(());
    }
    if runs.len() >= 1_000_000 {
        return Err(unsupported("ReiserFS file run limit exceeded"));
    }
    runs.push(Run { pos, len });
    Ok(())
}

impl Object {
    fn directory(&mut self, obj: u64, offset: u64, count: usize, body: &[u8]) -> io::Result<()> {
        let headers = count * 16;
        if self.mode != DIRECTORY
            || count == 0
            || headers >= body.len()
            || u64::from(le32(body, 0)) != offset
        {
            return Err(bad("invalid ReiserFS directory item"));
        }
        let mut end = body.len();
        for de in body[..headers].as_chunks::<16>().0 {
            let hash = le32(de, 0);
            let child = id(&de[4..]);
            let at = usize::from(le16(de, 12));
            let state = le16(de, 14);
            if at < headers || at >= end || hash <= self.last_hash || state & !4 != 0 {
                return Err(bad("invalid ReiserFS directory entry"));
            }
            let raw = &body[at..end];
            end = at;
            let len = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
            if len == 0 || raw[len..].iter().any(|&b| b != 0) {
                return Err(bad("invalid ReiserFS directory name"));
            }
            let name = &raw[..len];
            match (self.last_hash, hash, name) {
                (0, 1, b".") if child == obj => (),
                (1, 2, b"..") => (),
                (0 | 1, _, _) | (_, _, b"." | b"..") => {
                    return Err(bad("invalid ReiserFS dot entry"));
                }
                _ if state & 4 == 0 || (obj == ROOT && name == b".reiserfs_priv") => (),
                _ => {
                    let label = String::from_utf8_lossy(name)
                        .chars()
                        .map(|ch| {
                            if filesystem::unsafe_label_char(ch) {
                                '�'
                            } else {
                                ch
                            }
                        })
                        .collect();
                    self.children.push((child, label));
                }
            }
            self.last_hash = hash;
        }
        if end != headers {
            return Err(bad("gap in ReiserFS directory item"));
        }
        Ok(())
    }
}
