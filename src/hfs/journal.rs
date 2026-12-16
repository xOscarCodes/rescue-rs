//! Internal HFS+ journals. See docs/hfsjournal.md for the two block-list
//! formats and the references for layout and checksum coverage.
use super::{
    Cancel, Snapshot, View, bad, be16, be32, be64, check_cancel, filesystem, unsupported,
    volume_header,
};
use serde::Serialize;
use std::{
    io::{self, Seek, SeekFrom, Write},
    ops::Range,
    path::Path,
};

#[derive(Debug, Default, Serialize)]
pub struct JournalReport {
    /// Complete transactions in the active part of the ring.
    pub transactions: u64,
    /// Data records applied, including repeated writes to the same location.
    pub blocks: u64,
    /// Killed records consumed without writing their payload.
    pub skipped_blocks: u64,
    /// Applied records whose format supplied no payload checksum.
    pub unchecked_blocks: u64,
    /// Sum of applied payload lengths, excluding the journal header.
    pub bytes: u64,
}

/// Replay the initialized, internal journal of the HFS+ or HFSX volume at
/// `base` into a new full raw image. An empty journal yields an identical
/// logical copy. Any failure discards the temporary output.
pub fn replay_journal(
    image: &Path,
    dest: &Path,
    base: u64,
    cancel: &Cancel,
) -> io::Result<JournalReport> {
    check_cancel(cancel)?;
    let source = Snapshot::open(image)?;
    replay_in(&source, dest, base, source.size, cancel)
}
pub(crate) fn replay_in(
    snapshot: &Snapshot,
    dest: &Path,
    base: u64,
    end: u64,
    cancel: &Cancel,
) -> io::Result<JournalReport> {
    let source = View::new(&snapshot.file, 0, snapshot.size, cancel)?;
    let length = end
        .checked_sub(base)
        .ok_or_else(|| bad("HFS+ volume starts outside image"))?;
    let volume = View::new(&snapshot.file, base, length, cancel)?;
    let journal = Journal::open(&volume)?;
    let mut tmp = filesystem::stage(dest)?;

    // Validate first to avoid copying a large disk for an unusable log. Walk
    // again on the staged copy so the bytes applied are the bytes checked.
    journal.walk(&volume, |_, _| Ok(()))?;
    snapshot.check()?;
    let mut buf = vec![0; 256 * 1024];
    let mut offset = 0;
    while offset < source.len() {
        let n = (source.len() - offset).min(buf.len() as u64) as usize;
        source.read_at(offset, &mut buf[..n])?;
        tmp.write_all(&buf[..n])?;
        offset += n as u64;
    }

    // All reads and seeks are explicit. The journal and its info block are
    // excluded from the allowed targets, so earlier writes cannot alter it.
    let staged = View::new(&tmp, base, journal.volume_len, cancel)?;
    let mut file = tmp.as_file();
    let report = journal.walk(&staged, |target, bytes| {
        file.seek(SeekFrom::Start(base + target))?;
        file.write_all(bytes)
    })?;
    if Journal::open(&staged)? != journal {
        return Err(bad("HFS+ volume geometry or journal changed during replay"));
    }
    if report.transactions > 0 {
        file.sync_data()?;
        file.seek(SeekFrom::Start(base + journal.log.start))?;
        file.write_all(&journal.empty_header())?;
    }
    filesystem::publish(tmp, dest, snapshot, cancel)?;
    Ok(report)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Order {
    Big,
    Little,
}

impl Order {
    fn u16(self, b: &[u8], pos: usize) -> u16 {
        let n = be16(b, pos);
        if self == Self::Big { n } else { n.swap_bytes() }
    }

    fn u32(self, b: &[u8], pos: usize) -> u32 {
        let n = be32(b, pos);
        if self == Self::Big { n } else { n.swap_bytes() }
    }

    fn u64(self, b: &[u8], pos: usize) -> u64 {
        let n = be64(b, pos);
        if self == Self::Big { n } else { n.swap_bytes() }
    }
}

fn accumulate(state: u32, bytes: &[u8]) -> u32 {
    bytes.iter().fold(state, |sum, &byte| {
        sum.wrapping_add(u32::from(byte)) ^ (sum << 8)
    })
}

// Checksums cover bytes in storage order, with the checksum field zeroed.
fn verify(order: Order, bytes: &mut [u8], pos: usize) -> io::Result<()> {
    let expected = order.u32(bytes, pos);
    bytes[pos..pos + 4].fill(0);
    let actual = !accumulate(0, bytes);
    if actual != expected {
        return Err(bad("HFS+ journal header checksum mismatch"));
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
struct Journal {
    signature: u32,
    volume_len: u64,
    info: Range<u64>,
    log: Range<u64>,
    order: Order,
    // The sequence field at +44 is outside the checksummed prefix.
    header: [u8; 44],
    sector: u64,
    list_size: usize,
    start: u64,
    active: u64,
}

fn overlaps(a: &Range<u64>, b: &Range<u64>) -> bool {
    a.start < b.end && b.start < a.end
}

impl Journal {
    fn open(volume: &View<'_>) -> io::Result<Self> {
        let (vh, volume_len) = volume_header(volume)?;
        if be32(&vh, 4) & (1 << 13) == 0 {
            return Err(unsupported("HFS+ volume is not journaled"));
        }
        let bs = u64::from(be32(&vh, 40));
        let jib = u64::from(be32(&vh, 12)) * bs;
        let info = jib..jib + bs;
        if info.start < 1536 || info.end > volume_len - 1024 {
            return Err(bad("invalid HFS+ journal info block location"));
        }
        let mut b = [0; 52];
        volume.read_at(jib, &mut b)?;
        if be32(&b, 0) != 1 {
            return Err(unsupported("expected an initialized internal HFS+ journal"));
        }
        let offset = be64(&b, 36);
        let size = be64(&b, 44);
        let end = offset
            .checked_add(size)
            .ok_or_else(|| bad("HFS+ journal extent overflow"))?;
        let log = offset..end;
        if offset < 1536
            || !offset.is_multiple_of(bs)
            || !(1024..=1 << 30).contains(&size)
            || end > volume_len - 1024
            || overlaps(&info, &log)
        {
            return Err(bad("invalid HFS+ journal extent"));
        }
        let mut header = [0; 44];
        volume.read_at(offset, &mut header)?;
        let order = match &header[..4] {
            b"JNLx" => Order::Big,
            b"xLNJ" => Order::Little,
            _ => return Err(unsupported("expected HFS+ JNLx journal")),
        };
        verify(order, &mut header, 36)?;
        let sector = u64::from(order.u32(&header, 40));
        let list = u64::from(order.u32(&header, 32));
        if order.u32(&header, 4) != 0x12345678
            || order.u64(&header, 24) != size
            || !(512..=bs).contains(&sector)
            || !sector.is_power_of_two()
            || !size.is_multiple_of(sector)
            || size <= sector
            || !(512..=1 << 20).contains(&list)
            || !list.is_multiple_of(512)
            || list > size - sector
        {
            return Err(bad("invalid HFS+ journal geometry"));
        }
        let cursor = |at| {
            let p = order.u64(&header, at);
            if !(sector..=size).contains(&p) || !p.is_multiple_of(512) {
                return Err(bad("invalid HFS+ journal cursor"));
            }
            Ok(if p == size { sector } else { p })
        };
        let start = cursor(8)?;
        let end = cursor(16)?;
        let active = if end >= start {
            end - start
        } else {
            (size - start) + (end - sector)
        };
        Ok(Self {
            signature: be32(&vh, 0),
            volume_len,
            info,
            log,
            order,
            header,
            sector,
            list_size: list as usize,
            start,
            active,
        })
    }

    fn empty_header(&self) -> [u8; 44] {
        let mut header = self.header;
        header.copy_within(16..24, 8);
        let sum = !accumulate(0, &header);
        let raw = match self.order {
            Order::Big => sum.to_be_bytes(),
            Order::Little => sum.to_le_bytes(),
        };
        header[36..40].copy_from_slice(&raw);
        header
    }

    fn target(&self, number: u64, length: u64) -> io::Result<u64> {
        let start = number
            .checked_mul(self.sector)
            .ok_or_else(|| bad("HFS+ journal target overflow"))?;
        let end = start
            .checked_add(length)
            .ok_or_else(|| bad("HFS+ journal target overflow"))?;
        if end > self.volume_len
            || overlaps(&(start..end), &self.info)
            || overlaps(&(start..end), &self.log)
        {
            return Err(bad("HFS+ journal target outside volume or inside journal"));
        }
        Ok(start)
    }
}

// Monotonically spend the active byte count, even when a list header or
// payload straddles the end of the journal. Never read beyond the commit end.
struct Ring<'a> {
    volume: &'a View<'a>,
    journal: &'a Journal,
    pos: u64,
    left: u64,
}

impl Ring<'_> {
    fn read(&mut self, mut bytes: &mut [u8]) -> io::Result<()> {
        if bytes.len() as u64 > self.left {
            return Err(bad("incomplete HFS+ journal transaction"));
        }
        while !bytes.is_empty() {
            let len = (self.journal.log.end - self.pos).min(bytes.len() as u64) as usize;
            self.volume.read_at(self.pos, &mut bytes[..len])?;
            self.left -= len as u64;
            self.pos += len as u64;
            bytes = &mut bytes[len..];
            if self.pos == self.journal.log.end {
                self.pos = self.journal.log.start + self.journal.sector;
            }
        }
        Ok(())
    }
}

const CHECKSUMS: u32 = 1;
const FIRST: u32 = 2;

#[derive(Default)]
enum Chain {
    #[default]
    Start,
    Legacy {
        more: bool,
    },
    Modern {
        seq: u32,
        more: bool,
        checksums: bool,
    },
}

impl Chain {
    // TN1150 uses binfo[0].next as a continuation marker. Current Apple
    // journals use that word for a transaction sequence number instead.
    fn advance(&mut self, order: Order, h: &[u8]) -> io::Result<bool> {
        let flags = order.u32(h, 12);
        let seq = order.u32(h, 28);
        if flags & !(FIRST | CHECKSUMS) != 0 {
            return Err(unsupported("unknown HFS+ journal block-list flags"));
        }
        if matches!(self, Self::Legacy { .. }) || matches!(self, Self::Start) && flags == 0 {
            if flags != 0 {
                return Err(bad("mixed HFS+ journal formats"));
            }
            let first = !self.more();
            *self = Self::Legacy { more: seq != 0 };
            return Ok(first);
        }
        let first = flags & FIRST != 0;
        let checksums = flags & CHECKSUMS != 0;
        match *self {
            Self::Start if first => (),
            Self::Modern {
                seq: prev,
                more,
                checksums: checked,
            } => {
                if first {
                    if more || (seq != prev.wrapping_add(1) && (prev != 0 || seq != 0)) {
                        return Err(bad("out-of-order HFS+ journal transactions"));
                    }
                } else if seq != prev || checked != checksums {
                    return Err(bad("invalid HFS+ journal continuation"));
                }
            }
            _ => return Err(bad("missing first HFS+ journal block list")),
        }
        // A nonzero in-memory link left in slot zero by the Apple writer
        // implies another list. Never interpret its value as a disk address.
        *self = Self::Modern {
            seq,
            more: order.u64(h, 16) != 0,
            checksums,
        };
        Ok(first)
    }

    fn more(&self) -> bool {
        matches!(
            self,
            Self::Legacy { more: true } | Self::Modern { more: true, .. }
        )
    }
}

impl Journal {
    fn walk(
        &self,
        volume: &View<'_>,
        mut apply: impl FnMut(u64, &[u8]) -> io::Result<()>,
    ) -> io::Result<JournalReport> {
        let mut ring = Ring {
            volume,
            journal: self,
            pos: self.log.start + self.start,
            left: self.active,
        };
        let order = self.order;
        let mut report = JournalReport::default();
        let mut chain = Chain::default();
        let mut h = vec![0; self.list_size];
        let mut buffer = vec![0; 64 * 1024];
        while ring.left > 0 {
            ring.read(&mut h)?;
            verify(order, &mut h[..32], 8)?;
            let max = usize::from(order.u16(&h, 0));
            let count = usize::from(order.u16(&h, 2));
            // The first 16 bytes precede the descriptors, slot zero is
            // reserved and counts towards num_blocks.
            if count < 2 || count > max || max > h.len() / 16 - 1 {
                return Err(bad("invalid HFS+ journal block count"));
            }
            let used = u64::from(order.u32(&h, 4));
            let mut remaining = used
                .checked_sub(h.len() as u64)
                .filter(|&len| len <= ring.left)
                .ok_or_else(|| bad("invalid HFS+ journal list length"))?;
            if chain.advance(order, &h)? {
                report.transactions += 1;
            }
            let checksums = order.u32(&h, 12) & CHECKSUMS != 0;
            for item in h[32..16 * (count + 1)].as_chunks::<16>().0 {
                let number = order.u64(item, 0);
                let length = u64::from(order.u32(item, 8));
                if length == 0 || !length.is_multiple_of(512) || length > remaining {
                    return Err(bad("invalid HFS+ journal block length"));
                }
                remaining -= length;
                let killed = number == u64::MAX;
                let target = if killed {
                    0
                } else {
                    self.target(number, length)?
                };
                let mut sum = 0;
                let mut done = 0;
                while done < length {
                    let n = (length - done).min(buffer.len() as u64) as usize;
                    let bytes = &mut buffer[..n];
                    ring.read(bytes)?;
                    if !killed {
                        if checksums {
                            sum = accumulate(sum, bytes);
                        }
                        apply(target + done, bytes)?;
                    }
                    done += n as u64;
                }
                if killed {
                    report.skipped_blocks += 1;
                } else {
                    let actual = !sum;
                    if checksums && actual != order.u32(item, 12) {
                        return Err(bad("HFS+ journal payload checksum mismatch"));
                    }
                    report.blocks += 1;
                    report.bytes += length;
                    report.unchecked_blocks += u64::from(!checksums);
                }
            }
            if remaining != 0 {
                return Err(bad("unaccounted bytes in HFS+ journal block list"));
            }
        }
        if chain.more() {
            return Err(bad("missing HFS+ journal continuation"));
        }
        Ok(report)
    }
}
