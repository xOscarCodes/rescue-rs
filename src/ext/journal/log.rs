//! Bound the scan to one turn around the circular log. Only a matching commit
//! promotes a transaction's writes and revokes to the final replay map.
use super::{
    Checksums, File, Journal, JournalReport, MAGIC, Volume, bad, be32, io, unsupported, write_at,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const DESCRIPTOR: u32 = 1;
const COMMIT: u32 = 2;
const REVOKE: u32 = 5;
const ESCAPE: u32 = 1;
const SAME_UUID: u32 = 2;
const LAST_TAG: u32 = 8;

struct Payload {
    logical: u32,
    escape: bool,
    // An external log is not part of the private staged image. Match the
    // exact bytes seen in the scan before copying any payload, even on JBD
    // without checksums or with only a transaction-wide CRC.
    digest: Option<Box<[u8; 32]>>,
}

struct Transaction {
    writes: Vec<(u64, Payload)>,
    revokes: Vec<u64>,
    crc: u32,
    damaged: bool,
}

struct Log<'a, 'b> {
    journal: &'a Journal<'b>,
    volume: &'a Volume<'b>,
    sequence: u32,
    cursor: u32,
    left: u32,
    budget: usize,
}

impl Log<'_, '_> {
    fn next(&mut self) -> io::Result<(u32, Vec<u8>)> {
        if self.left == 0 {
            return Err(bad("JBD transaction exceeds journal ring"));
        }
        self.left -= 1;
        self.budget = self
            .budget
            .checked_sub(1)
            .ok_or_else(|| unsupported("JBD log exceeds record limit"))?;
        let logical = self.cursor;
        self.cursor += 1;
        if self.cursor == be32(&self.journal.header, 16) {
            self.cursor = be32(&self.journal.header, 20);
        }
        Ok((logical, self.journal.read(self.volume, logical)?))
    }

    fn descriptor(&mut self, block: &[u8], tx: &mut Transaction) -> io::Result<()> {
        let journal = self.journal;
        let sums = journal.checksums;
        sums.accumulate(&mut tx.crc, block);
        let mut tags = &sums.control(block)?[12..];
        // v2 adds two bytes of padding to the old tag. v3 always includes
        // the high block field, even on filesystems without JBD2_64BIT.
        let tag_size = match sums {
            Checksums::V3(_) => 16,
            _ => 8 + 4 * usize::from(journal.wide) + 2 * usize::from(sums.modern()),
        };
        let mut first = true;
        loop {
            let (tag, rest) = tags
                .split_at_checked(tag_size)
                .ok_or_else(|| bad("missing JBD last tag"))?;
            tags = rest;
            let flags = match sums {
                Checksums::V3(_) => be32(tag, 4),
                _ => be32(tag, 4) & 0xffff,
            };
            if flags & !(ESCAPE | SAME_UUID | LAST_TAG) != 0 {
                return Err(unsupported("unsupported JBD tag flags"));
            }
            if flags & SAME_UUID == 0 {
                let (uuid, rest) = tags
                    .split_at_checked(16)
                    .ok_or_else(|| bad("truncated JBD tag UUID"))?;
                // debugfs emits zero tag UUIDs in single-user logs. External
                // logs also require a verified owner in the JBD2 header.
                if uuid != [0; 16]
                    && uuid != &journal.header[48..64]
                    && uuid != &journal.fs[104..120]
                {
                    return Err(bad("foreign JBD tag UUID"));
                }
                tags = rest;
            } else if first && journal.external() {
                return Err(bad("missing initial external JBD tag UUID"));
            }
            first = false;
            let mut target = u64::from(be32(tag, 0));
            if journal.wide {
                target |= u64::from(be32(tag, 8)) << 32;
            }
            journal.check_target(target, self.volume)?;
            let (logical, bytes) = self.next()?;
            let escape = flags & ESCAPE != 0;
            sums.accumulate(&mut tx.crc, &bytes);
            // Defer payload damage until the commit. A torn final transaction
            // may have a descriptor but only some of its data on disk.
            tx.damaged |= !sums.payload(self.sequence, tag, &bytes)
                || if escape {
                    be32(&bytes, 0) != 0
                } else {
                    be32(&bytes, 0) == MAGIC
                };
            let digest = journal
                .external()
                .then(|| Box::new(Sha256::digest(&bytes).into()));
            tx.writes.push((
                target,
                Payload {
                    logical,
                    escape,
                    digest,
                },
            ));
            if flags & LAST_TAG != 0 {
                return Ok(());
            }
        }
    }

    fn revoke(&mut self, block: &[u8], tx: &mut Transaction) -> io::Result<()> {
        if !self.journal.revoke {
            return Err(bad("unexpected JBD revoke block"));
        }
        let data = self.journal.checksums.control(block)?;
        let end = be32(data, 12) as usize;
        let size = if self.journal.wide { 8 } else { 4 };
        if end < 16 || end > data.len() || !end.is_multiple_of(size) {
            return Err(bad("invalid JBD revoke length"));
        }
        self.budget = self
            .budget
            .checked_sub((end - 16) / size)
            .ok_or_else(|| unsupported("JBD log exceeds record limit"))?;
        for entry in data[16..end].chunks_exact(size) {
            let target = if self.journal.wide {
                u64::from_be_bytes(entry.try_into().unwrap())
            } else {
                u64::from(be32(entry, 0))
            };
            self.journal.check_target(target, self.volume)?;
            tx.revokes.push(target);
        }
        Ok(())
    }

    fn scan(&mut self, report: &mut JournalReport) -> io::Result<BTreeMap<u64, Payload>> {
        let mut final_blocks = BTreeMap::new();
        let mut tx = Transaction {
            writes: Vec::new(),
            revokes: Vec::new(),
            crc: !0,
            damaged: false,
        };
        let start = self.cursor;
        while self.left != 0 {
            let first = self.cursor == start;
            let (_, block) = self.next()?;
            let magic = be32(&block, 0) == MAGIC;
            let sequence = be32(&block, 8) == self.sequence;
            let kind = be32(&block, 4);
            if !magic || !sequence {
                // A nonzero log start promises a specific first transaction.
                // Without that anchor we cannot safely reset the journal.
                if first {
                    return Err(bad("invalid first JBD record or transaction sequence"));
                }
                // An unwritten slot or a stale transaction ends the active
                // log. If one header field still identifies a v2/v3 control,
                // check its CRC before treating the mismatch as a boundary.
                let sums = self.journal.checksums;
                if sums.modern() && (magic || sequence) {
                    match kind {
                        DESCRIPTOR | REVOKE => {
                            sums.control(&block)?;
                        }
                        COMMIT => sums.commit(&block, tx.crc)?,
                        _ => (),
                    }
                }
                break;
            }
            match kind {
                DESCRIPTOR => {
                    report.incomplete_tail = true;
                    self.descriptor(&block, &mut tx)?;
                }
                REVOKE => {
                    report.incomplete_tail = true;
                    self.revoke(&block, &mut tx)?;
                }
                COMMIT => {
                    self.journal.checksums.commit(&block, tx.crc)?;
                    if tx.damaged {
                        return Err(bad("invalid JBD payload checksum or escape"));
                    }
                    // A revoke suppresses every write up to and including
                    // this transaction. A later committed write wins again.
                    final_blocks.extend(tx.writes.drain(..));
                    report.revokes += tx.revokes.len() as u64;
                    for target in tx.revokes.drain(..) {
                        final_blocks.remove(&target);
                    }
                    report.transactions += 1;
                    report.incomplete_tail = false;
                    tx.crc = !0;
                    self.sequence = self.sequence.wrapping_add(1);
                }
                _ => return Err(bad("unknown JBD log record type")),
            }
        }
        Ok(final_blocks)
    }
}

impl Journal<'_> {
    pub(super) fn replay(
        &self,
        file: &File,
        base: u64,
        volume: &Volume<'_>,
    ) -> io::Result<JournalReport> {
        let cursor = be32(&self.header, 28);
        let sequence = be32(&self.header, 24);
        let mut report = JournalReport {
            transactions: 0,
            blocks: 0,
            revokes: 0,
            incomplete_tail: false,
            block_size: volume.bs,
            first_sequence: sequence,
            external_journal: self.external(),
        };
        if cursor != 0 {
            let mut log = Log {
                journal: self,
                volume,
                cursor,
                sequence,
                left: be32(&self.header, 16) - be32(&self.header, 20),
                budget: 1_048_576,
            };
            let writes = log.scan(&mut report)?;
            report.blocks = writes.len() as u64;
            for (target, payload) in writes {
                let mut bytes = self.read(volume, payload.logical)?;
                if let Some(expected) = payload.digest
                    && Sha256::digest(&bytes)[..] != expected[..]
                {
                    return Err(bad("external journal payload changed during replay"));
                }
                if payload.escape {
                    bytes[..4].copy_from_slice(&MAGIC.to_be_bytes());
                }
                write_at(file, base + target * volume.bs, &bytes)?;
            }
        }
        Ok(report)
    }
}
