//! JBD/JBD2 recovery. Both inputs are only ever opened for reading.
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
mod external;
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
    /// The copy still references a separate journal. Inspect it read-only.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub external_journal: bool,
}

// Control blocks have a fixed minimum size of 1024. Callers check bounds
// separately for variable-length tags and revoke records.
fn be32(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())
}

#[derive(PartialEq)]
struct Internal {
    runs: Vec<Run>,
    reserved: Vec<Range<u64>>,
}

impl Internal {
    fn open(volume: &Volume<'_>) -> io::Result<(Self, Vec<u8>)> {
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
        if u64::from(be32(&header, 16)) > count {
            return Err(bad("JBD log exceeds ext journal inode"));
        }
        Ok((Self { runs, reserved }, header))
    }

    // The entire logical file has already been checked for holes and overlap.
    fn physical(&self, logical: u32) -> u64 {
        let index = self
            .runs
            .partition_point(|r| r.logical <= u64::from(logical));
        let run = &self.runs[index - 1];
        run.physical + (u64::from(logical) - run.logical)
    }
}

enum Location<'a> {
    Internal(Internal),
    External(View<'a>),
}

struct Journal<'a> {
    fs: [u8; 1024],
    header: Vec<u8>,
    location: Location<'a>,
    checksums: Checksums,
    wide: bool,
    revoke: bool,
}

impl<'a> Journal<'a> {
    fn open(volume: &Volume<'_>, external: Option<View<'a>>) -> io::Result<Self> {
        let mut fs = [0; 1024];
        volume.image.read_at(1024, &mut fs)?;
        let compat = le32(&fs, 92);
        if compat & 4 == 0 {
            return Err(unsupported("ext filesystem has no journal"));
        }
        if compat & 0x400 != 0 {
            return Err(unsupported("ext4 fast commit is unsupported"));
        }
        let (location, header) = if let Some(view) = external {
            let header = external::header(volume, &fs, &view)?;
            (Location::External(view), header)
        } else {
            if le32(&fs, 224) == 0 || le32(&fs, 228) != 0 || fs[208..224] != [0; 16] {
                return Err(unsupported("expected an internal ext3/ext4 journal"));
            }
            let (mapping, header) = Internal::open(volume)?;
            (Location::Internal(mapping), header)
        };
        let version = be32(&header, 4);
        let max = be32(&header, 16);
        let first = be32(&header, 20);
        let start = be32(&header, 28);
        if be32(&header, 0) != MAGIC
            || !matches!(version, 3 | 4)
            || u64::from(be32(&header, 12)) != volume.bs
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
            location,
            checksums,
            wide: incompat & 2 != 0,
            revoke: incompat & 1 != 0,
        })
    }

    fn external(&self) -> bool {
        matches!(self.location, Location::External(_))
    }

    fn read(&self, volume: &Volume<'_>, logical: u32) -> io::Result<Vec<u8>> {
        match &self.location {
            Location::Internal(map) => volume.read_block(map.physical(logical)),
            Location::External(view) => {
                volume.charge(volume.bs)?;
                let mut bytes = vec![0; volume.bs as usize];
                view.read_at(u64::from(logical) * volume.bs, &mut bytes)?;
                Ok(bytes)
            }
        }
    }

    fn check_target(&self, block: u64, volume: &Volume<'_>) -> io::Result<()> {
        if block < u64::from(volume.bs == 1024) || block >= volume.image.len() / volume.bs {
            return Err(bad("JBD target outside filesystem"));
        }
        if let Location::Internal(map) = &self.location {
            let i = map.reserved.partition_point(|r| r.end <= block);
            if map.reserved.get(i).is_some_and(|r| r.start <= block) {
                return Err(bad("JBD target inside the journal"));
            }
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
        // Advance an internal log past the possibly incomplete transaction.
        // Never reset a separate journal or mark the filesystem clean.
        if let Location::Internal(map) = &self.location {
            let next = report
                .first_sequence
                .wrapping_add(report.transactions as u32)
                .wrapping_add(1);
            self.header[24..28].copy_from_slice(&next.to_be_bytes());
            self.header[28..32].fill(0);
            self.checksums.update_superblock(&mut self.header);
            write_at(file, base + map.physical(0) * volume.bs, &self.header)?;
        }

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

        // Reopen the staged filesystem. Its journal mapping or external
        // identity must still match, even after replaying a superblock.
        let staged = Volume::open_source(file, file.metadata()?.len(), base, cancel)?;
        let header = match &self.location {
            Location::Internal(original) => {
                let (map, header) = Internal::open(&staged)?;
                if map != *original {
                    return Err(bad("replayed ext journal mapping changed"));
                }
                header
            }
            Location::External(view) => external::header(&staged, &sb, view)?,
        };
        if self.header != header {
            return Err(bad("ext journal header changed during replay"));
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
    let source = Snapshot::open(image)?;
    replay_in(&source, None, dest, base, source.size, cancel)
}

/// Replay a matching, single-user ext3/ext4 journal_dev raw file into a
/// whole-disk copy of `image`. Both inputs stay unchanged. The copy keeps
/// its external UUID reference. Inspect it read-only, without mounting it
/// or reattaching the original journal. See `docs/extjournal.md`.
pub fn replay_external_journal(
    image: &Path,
    journal: &Path,
    dest: &Path,
    base: u64,
    cancel: &Cancel,
) -> io::Result<JournalReport> {
    cancel.check()?;
    let source = Snapshot::open(image)?;
    replay_in(&source, Some(journal), dest, base, source.size, cancel)
}

pub(crate) fn replay_in(
    source: &Snapshot,
    journal: Option<&Path>,
    dest: &Path,
    base: u64,
    end: u64,
    cancel: &Cancel,
) -> io::Result<JournalReport> {
    let journal = journal.map(Snapshot::raw).transpose()?;
    let external = journal.as_ref();
    if let Some(other) = external
        && source.identity()? == other.identity()?
    {
        return Err(bad("expected separate filesystem and journal images"));
    }
    let view = external
        .map(|s| View::new(&s.file, 0, s.size, cancel))
        .transpose()?;
    Journal::open(
        &Volume::open_source(&source.file, end, base, cancel)?,
        view.clone(),
    )?;
    let mut tmp = filesystem::stage(dest)?;
    let input = View::new(&source.file, 0, source.size, cancel)?;
    let mut input = io::BufReader::with_capacity(256 * 1024, input);
    if io::copy(&mut input, &mut tmp)? != source.size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    source.check()?;
    // An internal journal is part of this staged copy and cannot be
    // targeted. External payloads are fingerprinted before applying them.
    if let Some(journal) = external {
        journal.check()?;
    }
    let file = tmp.as_file();
    let volume = Volume::open_source(file, end, base, cancel)?;
    let journal = Journal::open(&volume, view)?;
    let report = journal.replay(file, base, &volume)?;
    journal.finish(file, base, &volume, &report, cancel)?;
    if let Some(journal) = external {
        filesystem::publish_checked(tmp, dest, &[source, journal], cancel)?;
    } else {
        filesystem::publish(tmp, dest, source, cancel)?;
    }
    Ok(report)
}
