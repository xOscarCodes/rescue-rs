//! External journal_dev images contain an ext superblock at byte 1024.
//! The JBD2 superblock occupies the following block. The log uses absolute
//! block numbers in this file, including both headers in s_maxlen.
use super::{View, Volume, bad, be32, io, le32, unsupported};
use crate::ext::{checksum_valid, le16, volume::METADATA_CSUM};

const JOURNAL_DEV: u64 = 8;

pub(super) fn header(
    volume: &Volume<'_>,
    fs: &[u8; 1024],
    image: &View<'_>,
) -> io::Result<Vec<u8>> {
    let uuid = &fs[208..224];
    let owner = &fs[104..120];
    // s_journal_dev is a host-specific device number and can be zero. Never
    // use it to locate or open anything. Require the explicit UUID link.
    if le32(fs, 224) != 0 {
        return Err(bad("external journal conflicts with an ext journal inode"));
    }
    if uuid == [0; 16] || owner == [0; 16] || uuid == owner {
        return Err(bad(
            "expected distinct ext filesystem and external journal UUIDs",
        ));
    }
    let mut sb = [0; 1024];
    image.read_at(1024, &mut sb)?;
    if le16(&sb, 56) != 0xef53
        || le32(&sb, 76) != 1
        || le32(&sb, 96) != JOURNAL_DEV
        || le32(&sb, 92) != 0
        || le32(&sb, 100) & !METADATA_CSUM != 0
    {
        return Err(unsupported(
            "expected a supported raw ext journal_dev image",
        ));
    }
    if !checksum_valid(&sb) || &sb[104..120] != uuid {
        return Err(bad("external journal superblock checksum or UUID mismatch"));
    }
    let first_data = u64::from(volume.bs == 1024);
    let header_block = first_data + 1;
    let blocks = le32(&sb, 4);
    // A whole, block-aligned image. No partition offsets or trailing data.
    if le32(&sb, 24) != le32(fs, 24)
        || le32(&sb, 28) != le32(fs, 24)
        || le32(&sb, 20) != first_data
        || le32(&sb, 336) != 0
        || blocks <= header_block + 1
        || blocks * volume.bs != image.len()
    {
        return Err(bad("invalid external journal size or block geometry"));
    }
    let mut header = vec![0; volume.bs as usize];
    image.read_at(header_block * volume.bs, &mut header)?;
    if be32(&header, 4) != 4
        || u64::from(be32(&header, 16)) != blocks
        || u64::from(be32(&header, 20)) != header_block + 1
        || &header[48..64] != uuid
    {
        return Err(bad("external JBD2 bounds, version or UUID mismatch"));
    }
    // Only the v2 superblock has the UUID and single-owner registration.
    // Even a log with no descriptors must unambiguously belong to this FS.
    if be32(&header, 64) != 1
        || &header[256..272] != owner
        || header[272..1024].iter().any(|&b| b != 0)
    {
        return Err(unsupported(
            "external journal has missing, foreign or multiple users",
        ));
    }
    Ok(header)
}
