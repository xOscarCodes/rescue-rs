//! Internal JBD/JBD2 recovery. The source is only ever opened for reading.
//! All proposed writes are validated before the temporary copy is modified.
use super::{
    Cancel, Data, Snapshot, View, Volume, bad, filesystem, le32, map::Run, unsupported,
    volume::crc32c,
};
use serde::Serialize;
use std::{
    fs::File,
    io::{self, Seek, SeekFrom, Write},
    ops::Range,
    path::Path,
};

mod checksum;
mod log;
use checksum::Checksums;

const MAGIC: u32 = 0xc03b3998;
const RECOVER: u64 = 4;

#[derive(Debug, Clone, Serialize)]
pub struct JournalReport {
    /// Consecutive committed transactions accepted, including revoke-only ones.
    pub transactions: u64,
    /// Distinct destination blocks after revocation and replacement.
    pub blocks: u64,
    /// Revoke entries in committed transactions.
    pub revokes: u64,
    /// A transaction started but had no matching commit.
    pub incomplete_tail: bool,
    pub block_size: u64,
    pub first_sequence: u32,
}

// Control blocks have a fixed minimum size of 1024. Callers check bounds
// separately for variable-length tags and revoke records.
fn be32(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())
}

struct Journal {
    fs: [u8; 1024],
    header: Vec<u8>,
    runs: Vec<Run>,
    reserved: Vec<Range<u64>>,
    checksums: Checksums,
    wide: bool,
    revoke: bool,
}

impl Journal {
    fn open(volume: &Volume<'_>) -> io::Result<Self> {
        let mut fs = [0; 1024];
        volume.image.read_at(1024, &mut fs)?;
        let compat = le32(&fs, 92);
        if compat & 4 == 0 || le32(&fs, 224) == 0 || le32(&fs, 228) != 0 || fs[208..224] != [0; 16]
        {
            return Err(unsupported("expected an internal ext3/ext4 journal"));
        }
        if compat & 0x400 != 0 {
            return Err(unsupported("ext4 fast commit is unsupported"));
        }
        let inode = volume.journal_inode()?;
        if !inode.regular() || inode.size == 0 || !inode.size.is_multiple_of(volume.bs) {
            return Err(bad("invalid ext journal inode"));
        }
        let (Data::Blocks(runs), reserved) = volume.map_with_allocations(&inode)? else {
            return Err(bad("inline ext journal"));
        };
        let mut count = 0;
        for run in &runs {
            if run.logical != count {
                return Err(bad("sparse ext journal"));
            }
            count += run.count;
        }
        if count != inode.size / volume.bs {
            return Err(bad("inconsistent ext journal length"));
        }
        let header = volume.read_block(runs[0].physical)?;
        let version = be32(&header, 4);
        let max = be32(&header, 16);
        let first = be32(&header, 20);
        let start = be32(&header, 28);
        if be32(&header, 0) != MAGIC
            || !matches!(version, 3 | 4)
            || u64::from(be32(&header, 12)) != volume.bs
            || u64::from(max) > count
            || first == 0
            || first >= max
            || (start != 0 && !(first..max).contains(&start))
        {
            return Err(bad("invalid JBD superblock or log bounds"));
        }
        if start != 0 && volume.incompat & RECOVER == 0 {
            return Err(bad(
                "active journal on an ext volume without needs_recovery",
            ));
        }
        if be32(&header, 32) != 0 {
            return Err(bad("ext journal records an earlier I/O error"));
        }
        let (compat, incompat) = if version == 4 {
            if be32(&header, 64) != 1 || be32(&header, 44) != 0 || be32(&header, 40) & !0x1f != 0 {
                return Err(unsupported("shared journal or unsupported JBD2 features"));
            }
            (be32(&header, 36), be32(&header, 40))
        } else {
            (0, 0)
        };
        let checksums = Checksums::open(&header, compat, incompat)?;
        if incompat & 4 != 0 && checksums == Checksums::None {
            return Err(bad("asynchronous JBD2 commits require checksums"));
        }
        Ok(Self {
            fs,
            header,
            runs,
            reserved,
            checksums,
            wide: incompat & 2 != 0,
            revoke: incompat & 1 != 0,
        })
    }

    // The entire logical file has already been checked for holes and overlap.
    fn physical(&self, logical: u32) -> u64 {
        let index = self
            .runs
            .partition_point(|r| r.logical <= u64::from(logical));
        let run = &self.runs[index - 1];
        run.physical + (u64::from(logical) - run.logical)
    }

    fn check_target(&self, block: u64, volume: &Volume<'_>) -> io::Result<()> {
        let i = self.reserved.partition_point(|r| r.end <= block);
        if block < u64::from(volume.bs == 1024)
            || block >= volume.image.len() / volume.bs
            || self.reserved.get(i).is_some_and(|r| r.start <= block)
        {
            return Err(bad("JBD target outside filesystem or inside the journal"));
        }
        Ok(())
    }

    fn finish(
        mut self,
        file: &File,
        base: u64,
        volume: &Volume<'_>,
        report: &JournalReport,
        cancel: &Cancel,
    ) -> io::Result<()> {
        if volume.incompat & RECOVER == 0 {
            return Ok(());
        }
        // As in journal recovery by e2fsck, skip the possibly incomplete
        // transaction ID. Do not erase log contents or mark the filesystem clean.
        let next = report
            .first_sequence
            .wrapping_add(report.transactions as u32)
            .wrapping_add(1);
        self.header[24..28].copy_from_slice(&next.to_be_bytes());
        self.header[28..32].fill(0);
        self.checksums.update_superblock(&mut self.header);
        write_at(file, base + self.runs[0].physical * volume.bs, &self.header)?;

        // A committed transaction may itself have updated the primary ext
        // superblock. Keep those updates and verify its identity before use.
        let mut sb = [0; 1024];
        volume.image.read_at(1024, &mut sb)?;
        for range in [
            0..8,
            20..44,
            56..58,
            76..80,
            84..96,
            104..120,
            208..232,
            254..256,
            336..340,
        ] {
            if sb[range.clone()] != self.fs[range] {
                return Err(bad("journal changed ext identity or geometry"));
            }
        }
        let features = le32(&sb, 96) & !RECOVER;
        if features != volume.incompat & !RECOVER
            || (le32(&sb, 100) ^ le32(&self.fs, 100)) & 0x400 != 0
        {
            return Err(bad("journal changed ext layout features"));
        }
        let csum = le32(&sb, 100) & 0x400 != 0;
        if csum && u64::from(crc32c(!0, &sb[..1020])) != le32(&sb, 1020) {
            return Err(bad("replayed ext superblock checksum mismatch"));
        }
        sb[96..100].copy_from_slice(&(features as u32).to_le_bytes());
        if csum {
            let crc = crc32c(!0, &sb[..1020]);
            sb[1020..].copy_from_slice(&crc.to_le_bytes());
        }
        write_at(file, base + 1024, &sb)?;

        // Reopen from the staged bytes. Updates to a group descriptor, inode
        // table or bitmap must leave the internal journal valid and in place.
        let staged = Volume::open_source(file, file.metadata()?.len(), base, cancel)?;
        let verified = Journal::open(&staged)?;
        if self.runs != verified.runs
            || self.reserved != verified.reserved
            || self.header != verified.header
        {
            return Err(bad("replayed ext journal mapping changed"));
        }
        Ok(())
    }
}

fn write_at(mut file: &File, at: u64, bytes: &[u8]) -> io::Result<()> {
    file.seek(SeekFrom::Start(at))?;
    file.write_all(bytes)
}

/// Replay committed internal JBD/JBD2 transactions to a new whole-image raw
/// copy. The volume starts at the absolute byte offset `base`. An already
/// clean, empty journal gives an unchanged copy. See `docs/extjournal.md`.
pub fn replay_journal(
    image: &Path,
    dest: &Path,
    base: u64,
    cancel: &Cancel,
) -> io::Result<JournalReport> {
    replay_in(&Snapshot::open(image)?, dest, base, cancel)
}
pub(crate) fn replay_in(
    source: &Snapshot,
    dest: &Path,
    base: u64,
    cancel: &Cancel,
) -> io::Result<JournalReport> {
    Journal::open(&Volume::open(source, base, cancel)?)?;
    let mut tmp = filesystem::stage(dest)?;
    let input = View::new(&source.file, 0, source.size, cancel)?;
    let mut input = io::BufReader::with_capacity(256 * 1024, input);
    if io::copy(&mut input, &mut tmp)? != source.size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    source.check()?;
    // Scan and replay the same staged bytes. Journal data and mapping blocks
    // cannot be targets, so all payloads stay immutable throughout replay.
    let file = tmp.as_file();
    let volume = Volume::open_source(file, source.size, base, cancel)?;
    let journal = Journal::open(&volume)?;
    let report = journal.replay(file, base, &volume)?;
    journal.finish(file, base, &volume, &report, cancel)?;
    filesystem::publish(tmp, dest, source, cancel)?;
    Ok(report)
}
