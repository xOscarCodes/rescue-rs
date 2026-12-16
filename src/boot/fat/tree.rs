//! Cross-check each FAT independently against all live short entries.
//! An unreadable or over-budget tree is inconclusive, never a vote for the
//! other copy. Deleted slots and long names do not own allocation chains.
use super::{Fat, Volume, invalid, io, le16, le32};

#[derive(Clone, Copy, Default)]
pub(super) struct Evidence {
    pub(super) label: Option<[u8; 11]>,
    pub(super) dirs: u64,
    pub(super) files: u64,
}

#[derive(Clone, Copy)]
struct Directory {
    first: u64,
    parent: Option<u64>,
}

struct Tree<'a> {
    fat: Fat,
    table: &'a [u8],
    seen: Vec<bool>,
    pending: Vec<Directory>,
    evidence: Evidence,
    budget: u64,
}

pub(super) fn cluster(b: &[u8]) -> u64 {
    le16(b, 20) << 16 | le16(b, 26)
}

pub(super) fn dots(b: &[u8], first: u64, parent: u64) -> bool {
    b[..11] == *b".          "
        && b[32..43] == *b"..         "
        && b[11] == 0x10
        && b[43] == 0x10
        && cluster(b) == first
        && cluster(&b[32..]) == parent
        && le32(b, 28) == 0
        && le32(b, 60) == 0
}

impl Fat {
    pub(super) fn audit(self, v: &Volume<'_>, table: &[u8]) -> io::Result<Option<Evidence>> {
        if !self.header(table) {
            return Ok(None);
        }
        let mut tree = Tree {
            fat: self,
            table,
            seen: vec![false; self.count as usize + 2],
            pending: vec![Directory {
                first: self.root,
                parent: None,
            }],
            evidence: Evidence::default(),
            budget: 256 << 20,
        };
        let mut buf = vec![0; self.fixed.max(self.unit) as usize];
        while let Some(dir) = tree.pending.pop() {
            if !tree.directory(v, dir, &mut buf)? {
                return Ok(None);
            }
        }
        // No allocated chain may be lost. A bad cluster is never a link.
        for n in 2..self.count + 2 {
            if n % 65536 == 0 && v.disk.cancelled() {
                return Err(io::Error::other("cancelled"));
            }
            let link = self.entry(table, n);
            if !tree.seen[n as usize] && link != 0 && link != self.mask() - 8 {
                return Ok(None);
            }
        }
        Ok(Some(tree.evidence))
    }
}

impl Tree<'_> {
    fn claim(&mut self, n: u64) -> bool {
        self.fat.cluster(n) && !std::mem::replace(&mut self.seen[n as usize], true)
    }

    fn file(&mut self, mut n: u64, size: u64) -> bool {
        if size == 0 {
            return n == 0;
        }
        for _ in 0..size.div_ceil(self.fat.unit) {
            if !self.claim(n) {
                return false;
            }
            n = self.fat.entry(self.table, n);
        }
        self.fat.eoc(n)
    }

    fn directory(&mut self, v: &Volume<'_>, dir: Directory, buf: &mut [u8]) -> io::Result<bool> {
        let fixed = dir.first == 0;
        let mut n = dir.first;
        let mut end = false;
        loop {
            let (at, len) = if fixed {
                (self.fat.heap() - self.fat.fixed, self.fat.fixed)
            } else {
                if !self.claim(n) {
                    return Ok(false);
                }
                (self.fat.heap() + (n - 2) * self.fat.unit, self.fat.unit)
            };
            self.budget = self
                .budget
                .checked_sub(len)
                .ok_or_else(|| invalid("FAT directory byte limit exceeded"))?;
            if !end {
                let bytes = &mut buf[..len as usize];
                v.disk.read_at(at, bytes)?;
                let entries = if let Some(parent) = dir.parent
                    && n == dir.first
                {
                    if !dots(bytes, n, parent) {
                        return Ok(false);
                    }
                    &bytes[64..]
                } else {
                    &bytes[..]
                };
                for b in entries.as_chunks::<32>().0 {
                    if b[0] == 0 {
                        end = true;
                        break;
                    }
                    if b[0] == 0xe5 || b[11] == 0x0f {
                        continue;
                    }
                    if matches!(b[0], b'.' | b' ')
                        || b[..11].iter().any(|&x| x < 32 && x != 5)
                        || b[11] & 0xc0 != 0
                    {
                        return Ok(false);
                    }
                    let first = cluster(b);
                    let size = le32(b, 28);
                    if b[11] & 8 != 0 {
                        if b[11] & 16 != 0
                            || dir.parent.is_some()
                            || first != 0
                            || size != 0
                            || self.evidence.label.is_some()
                        {
                            return Ok(false);
                        }
                        self.evidence.label = Some(b[..11].try_into().unwrap());
                    } else if b[11] & 16 != 0 {
                        if size != 0 || !self.fat.cluster(first) {
                            return Ok(false);
                        }
                        if self.evidence.dirs >= 262_144 {
                            return Err(invalid("FAT directory count limit exceeded"));
                        }
                        self.evidence.dirs += 1;
                        self.pending.push(Directory {
                            first,
                            // Even on FAT32 a child of the root stores zero.
                            parent: Some(if dir.parent.is_none() { 0 } else { dir.first }),
                        });
                    } else {
                        if !self.file(first, size) {
                            return Ok(false);
                        }
                        self.evidence.files += 1;
                    }
                }
            }
            if fixed {
                return Ok(true);
            }
            n = self.fat.entry(self.table, n);
            if self.fat.eoc(n) {
                return Ok(true);
            }
        }
    }
}
