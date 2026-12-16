//! Resolve paths through parent CNIDs independently of leaf order. The catalog
//! can contain a child before the record giving its directory a name.
use super::{
    DATA, Entry, Fork, RESOURCE, Storage, View, Volume, bad, be16, be32, be64, disjoint,
    filesystem, invalid, tree, unsupported,
};
use std::{
    collections::{HashMap, HashSet},
    io,
};

const ROOT: u32 = 2;
const RESOURCE_ID: u64 = 1 << 32;
const RESOURCE_SUFFIX: &str = "/..namedfork/rsrc";

struct Record<'a> {
    id: u32,
    parent: u32,
    name: &'a [u8],
    file: Option<&'a [u8]>,
}

fn records(
    image: &View<'_>,
    catalog: &Fork,
    mut visit: impl FnMut(Record<'_>) -> io::Result<()>,
) -> io::Result<()> {
    tree::leaves(image, catalog, |raw| {
        if image.cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        if raw.len() < 10 {
            return Err(bad("short HFS+ catalog record"));
        }
        let key = be16(raw, 0) as usize + 2;
        if key > 518 || key + 2 > raw.len() || key != 8 + 2 * be16(raw, 6) as usize {
            return Err(bad("invalid HFS+ catalog key"));
        }
        let parent = be32(raw, 2);
        let body = &raw[key..];
        let file = match be16(body, 0) {
            1 if body.len() >= 88 => None,
            2 if body.len() >= 248 => Some(body),
            // Thread records map a CNID back to a key, not a separate entry.
            3 | 4 if key == 8 && body.len() >= 10 => return Ok(()),
            _ => return Err(bad("unknown or incomplete HFS+ catalog record")),
        };
        let id = be32(body, 8);
        if key == 8 || (id < 16 && !(id == ROOT && parent == 1 && file.is_none())) {
            return Err(bad("invalid HFS+ catalog ID or name"));
        }
        visit(Record {
            id,
            parent,
            name: &raw[8..key],
            file,
        })
    })
}

fn name(bytes: &[u8]) -> String {
    let units = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(u16::from_be_bytes);
    let label: String = char::decode_utf16(units)
        .map(|r| match r {
            Ok(c) if !filesystem::unsafe_label_char(c) => c,
            _ => '�',
        })
        .collect();
    match label.as_str() {
        "." | ".." => "�".to_owned(),
        _ => label,
    }
}

type Folders = HashMap<u32, (u32, String)>;

fn path(record: &Record<'_>, folders: &Folders) -> io::Result<String> {
    let leaf = name(record.name);
    let mut pieces = vec![leaf.as_str()];
    let mut len = leaf.len() + 1;
    let mut parent = record.parent;
    while parent != ROOT {
        let (next, label) = folders
            .get(&parent)
            .ok_or_else(|| bad("missing HFS+ parent folder"))?;
        len += label.len() + 1;
        if len > 4096 || pieces.len() >= 512 {
            return Err(bad("cyclic or excessive HFS+ path"));
        }
        pieces.push(label);
        parent = *next;
    }
    let mut path = String::with_capacity(len);
    for component in pieces.iter().rev() {
        path.push('/');
        path.push_str(component);
    }
    Ok(path)
}

impl Volume<'_> {
    fn folders(&self) -> io::Result<Folders> {
        let mut folders = Folders::new();
        let mut ids = HashSet::new();
        let mut bytes = 0;
        records(&self.image, &self.catalog, |r| {
            if ids.len() >= 2_000_000 {
                return Err(unsupported("HFS+ catalog entry limit exceeded"));
            }
            if !ids.insert(r.id) {
                return Err(bad("duplicate HFS+ catalog ID"));
            }
            if r.file.is_none() {
                let label = name(r.name);
                bytes += label.len();
                if bytes > 32 << 20 || folders.len() >= 500_000 {
                    return Err(unsupported("HFS+ directory index limit exceeded"));
                }
                folders.insert(r.id, (r.parent, label));
            }
            Ok(())
        })?;
        if !folders.contains_key(&ROOT) {
            return Err(bad("missing HFS+ root folder"));
        }
        Ok(folders)
    }

    pub(super) fn walk(&mut self, mut visit: impl FnMut(Entry)) -> io::Result<()> {
        let folders = self.folders()?;
        let mut budget = 128usize << 20;
        records(&self.image, &self.catalog, |r| {
            if r.id == ROOT {
                return Ok(());
            }
            let path = path(&r, &folders)?;
            let (data, resource) = self.storage.forks(&self.image, &r)?;
            let has_resource = r.file.is_some_and(|file| be64(file, 168) != 0);
            let cost = path.len()
                + if has_resource {
                    path.len() + RESOURCE_SUFFIX.len()
                } else {
                    0
                };
            budget = budget
                .checked_sub(cost)
                .ok_or_else(|| unsupported("HFS+ listing exceeds path budget"))?;
            let mut entry = Entry {
                id: r.id as u64,
                path,
                size: r.file.map_or(0, |file| be64(file, 88)),
                deleted: false,
                directory: r.file.is_none(),
                recoverable: data.is_some(),
            };
            if let Some(file) = r.file.filter(|_| has_resource) {
                visit(entry.clone());
                if self.image.cancelled() {
                    return Err(io::Error::other("cancelled"));
                }
                entry.path.push_str(RESOURCE_SUFFIX);
                entry.id |= RESOURCE_ID;
                entry.size = be64(file, 168);
                entry.recoverable = resource.is_some();
            }
            visit(entry);
            Ok(())
        })
    }

    pub(super) fn lookup(&mut self, id: u64) -> io::Result<Fork> {
        if id >= 2 * RESOURCE_ID || (id as u32) < 16 {
            return Err(invalid("invalid HFS+ file ID"));
        }
        // Finish validating the leaf chain, including uniqueness of this
        // record, before staging any bytes.
        let mut selected = None;
        records(&self.image, &self.catalog, |r| {
            if r.id != id as u32 {
                return Ok(());
            }
            if selected.is_some() {
                return Err(bad("duplicate HFS+ file ID"));
            }
            let (data, resource) = self.storage.forks(&self.image, &r)?;
            selected = if id & RESOURCE_ID != 0 {
                resource
            } else {
                data
            };
            if selected.is_none() {
                return Err(unsupported("unsupported or damaged HFS+ file fork"));
            }
            Ok(())
        })?;
        selected.ok_or_else(|| invalid("HFS+ file ID not found"))
    }
}

impl Storage {
    fn forks(
        &mut self,
        image: &View<'_>,
        record: &Record<'_>,
    ) -> io::Result<(Option<Fork>, Option<Fork>)> {
        let Some(file) = record.file else {
            return Ok((None, None));
        };
        // Classic Mac OS may leave the POSIX mode unset. Reject special files,
        // UF_COMPRESSED, symlinks and indirect hard-link records.
        if !matches!(be16(file, 42) & 0xf000, 0 | 0x8000)
            || file[41] & 0x20 != 0
            || matches!(&file[48..56], b"hlnkhfs+" | b"fdrpMACS" | b"slnkrhap")
        {
            return Ok((None, None));
        }
        let data = self.user_fork(image, record.id, DATA, &file[88..168])?;
        let resource = if be64(file, 168) != 0 {
            self.user_fork(image, record.id, RESOURCE, &file[168..248])?
        } else {
            None
        };
        if let (Some(d), Some(r)) = (&data, &resource) {
            let mut spans: Vec<_> = d
                .runs
                .iter()
                .chain(&r.runs)
                .map(|r| r.bytes.clone())
                .collect();
            if disjoint(&mut spans).is_err() {
                return Ok((None, None));
            }
        }
        Ok((data, resource))
    }

    fn user_fork(
        &mut self,
        image: &View<'_>,
        id: u32,
        kind: u8,
        raw: &[u8],
    ) -> io::Result<Option<Fork>> {
        // A malformed fork does not hide unrelated records. Propagate real
        // read failures, cancellation and global budget errors to the caller.
        let Ok(fork) = Fork::parse(raw, id, kind, self.bs, image.len(), &self.overflow) else {
            return Ok(None);
        };
        for run in &fork.runs {
            let i = self.reserved.partition_point(|r| r.end <= run.bytes.start);
            if self
                .reserved
                .get(i)
                .is_some_and(|r| r.start < run.bytes.end)
                || !self.bitmap.allocated(image, &run.bytes)?
            {
                return Ok(None);
            }
        }
        Ok(Some(fork))
    }
}
