//! Iterate directory leaves in logical order, including possible names in slack.
use super::{Data, Entry, Inode, Volume, bad, le16, le32, unsupported, volume::crc32c};
use std::{collections::HashSet, io};

const INDEX: u64 = 0x1000;

struct Walker<'a, 'b, F> {
    volume: &'a Volume<'b>,
    visit: F,
    pending: Vec<(u64, String)>,
    seen_dirs: HashSet<u64>,
    named_deleted: HashSet<u64>,
    remaining: usize,
    remaining_path_bytes: usize,
}

impl Volume<'_> {
    pub(super) fn walk(&self, visit: impl FnMut(Entry)) -> io::Result<()> {
        let mut walker = Walker {
            volume: self,
            visit,
            pending: vec![(2, String::new())],
            seen_dirs: HashSet::from([2]),
            named_deleted: HashSet::new(),
            remaining: 2_000_000,
            remaining_path_bytes: 128 << 20,
        };
        while let Some((id, parent)) = walker.pending.pop() {
            let dir = self.inode(id)?;
            if !dir.directory() || dir.deleted {
                return Err(bad("invalid ext directory inode"));
            }
            if dir.size > 512 << 20 {
                return Err(unsupported("ext directory exceeds scan limit"));
            }
            match self.map(&dir)? {
                Data::Inline(bytes) => {
                    if bytes.len() < 60 {
                        return Err(bad("short ext inline directory"));
                    }
                    // The leading u32 is the parent inode. The i_block and
                    // system.data areas are separate chains of directory entries.
                    walker.records(&bytes[4..60], &parent)?;
                    walker.records(&bytes[60..], &parent)?;
                }
                Data::Blocks(runs) => {
                    if dir.size == 0 || !dir.size.is_multiple_of(self.bs) {
                        return Err(bad("invalid ext directory length"));
                    }
                    let mut logical = 0;
                    for run in runs {
                        if run.logical != logical {
                            return Err(bad("hole in ext directory"));
                        }
                        let n = run.count.min(dir.size / self.bs - logical);
                        for i in 0..n {
                            let block = self.read_block(run.physical + i)?;
                            // An indexed directory stores its hash tree in block
                            // zero and fake empty directory records. We traverse
                            // the leaves directly, never following hash pointers.
                            let internal = dir.flags & INDEX != 0
                                && (logical == 0
                                    || (le32(&block, 0) == 0 && record_len(&block) == block.len()));
                            if !internal {
                                walker.records(leaf(&dir, &block)?, &parent)?;
                            }
                            logical += 1;
                        }
                    }
                    if logical != dir.size / self.bs {
                        return Err(bad("incomplete ext directory"));
                    }
                }
            }
        }
        self.deleted_candidates(|id| {
            if !walker.named_deleted.contains(&id) {
                walker.entry(id, format!("/#deleted/{id}"), true)?;
            }
            Ok(())
        })
    }
}

fn leaf<'a>(dir: &Inode, block: &'a [u8]) -> io::Result<&'a [u8]> {
    if let Some(seed) = dir.checksum_seed {
        let (entries, tail) = block.split_at(block.len() - 12);
        if tail[..8] != [0, 0, 0, 0, 12, 0, 0, 0xde]
            || crc32c(seed, entries) as u64 != le32(tail, 8)
        {
            return Err(bad("ext directory leaf checksum mismatch"));
        }
        return Ok(entries);
    }
    Ok(block)
}

fn record_len(bytes: &[u8]) -> usize {
    match le16(bytes, 4) {
        0xffff | 0 if bytes.len() == 65536 => 65536,
        len => len as usize,
    }
}

fn damage(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::InvalidData | io::ErrorKind::Unsupported
    )
}

impl<F: FnMut(Entry)> Walker<'_, '_, F> {
    fn records(&mut self, mut bytes: &[u8], parent: &str) -> io::Result<()> {
        while !bytes.is_empty() {
            let len = self.record(bytes, parent, false)?;
            bytes = &bytes[len..];
        }
        Ok(())
    }

    fn record(&mut self, bytes: &[u8], parent: &str, slack: bool) -> io::Result<usize> {
        if bytes.len() < 8 {
            return Err(bad("short ext directory entry"));
        }
        let id = le32(bytes, 0);
        let len = record_len(bytes);
        let size = if self.volume.incompat & 2 != 0 {
            bytes[6] as usize
        } else {
            le16(bytes, 6) as usize
        };
        let used = (8 + size).next_multiple_of(4);
        if len > bytes.len() || len < used || !len.is_multiple_of(4) || size > 255 {
            return Err(bad("invalid ext directory entry length"));
        }
        let name = &bytes[8..8 + size];
        if id != 0 && !matches!(name, b"." | b"..") {
            if name.is_empty() || name.contains(&0) || name.contains(&b'/') {
                return Err(bad("invalid ext directory name"));
            }
            let label =
                String::from_utf8_lossy(name).replace(crate::filesystem::unsafe_label_char, "�");
            self.entry(id, format!("{parent}/{label}"), slack)?;
        }
        // Deletion normally enlarges the previous entry's rec_len. Parse
        // aligned residual records only; malformed slack is not a live error.
        if !slack {
            let mut rest = &bytes[used..len];
            while rest.len() >= 8 {
                match self.record(rest, parent, true) {
                    Ok(n) => rest = &rest[n..],
                    Err(e) if damage(&e) => break,
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(len)
    }

    fn entry(&mut self, id: u64, path: String, stale: bool) -> io::Result<()> {
        self.volume.check_cancel()?;
        if self.remaining == 0 || path.len() > 4096 || path.len() > self.remaining_path_bytes {
            return Err(io::Error::other("ext directory listing limit exceeded"));
        }
        self.remaining -= 1;
        // A name in slack never identifies an allocated inode. It may have
        // been reused, even if its current mode and size look plausible.
        if stale && self.volume.allocated(id)? {
            return Ok(());
        }
        let inode = match self.volume.inode(id) {
            Ok(v) => v,
            Err(e) if stale && damage(&e) => return Ok(()),
            Err(e) => return Err(e),
        };
        if inode.deleted {
            if !inode.regular() || !self.named_deleted.insert(id) {
                return Ok(());
            }
        } else if inode.directory() {
            if !self.seen_dirs.insert(id) {
                return Err(bad("cyclic or duplicate ext directory"));
            }
            if !inode.encrypted() {
                self.pending.push((id, path.clone()));
            }
        }
        let recoverable = if inode.regular() {
            match self.volume.map(&inode) {
                Ok(_) => true,
                Err(e) if damage(&e) => false,
                Err(e) => return Err(e),
            }
        } else {
            false
        };
        self.remaining_path_bytes -= path.len();
        (self.visit)(Entry {
            id,
            path,
            size: inode.size,
            deleted: inode.deleted,
            directory: inode.directory(),
            recoverable,
        });
        Ok(())
    }
}
