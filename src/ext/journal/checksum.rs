//! JBD2 checksum formats. v1 covers descriptors plus their payload blocks
//! in log order. v2/v3 use independent CRC32C values seeded by the journal UUID.
use super::{bad, be32, crc32c, io, unsupported};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Checksums {
    None,
    V1,
    V2(u32),
    V3(u32),
}

// The checksum field is treated as four zero bytes, including on 4K blocks.
fn crc_at(seed: u32, bytes: &[u8], at: usize) -> u32 {
    let crc = crc32c(seed, &bytes[..at]);
    crc32c(crc32c(crc, &[0; 4]), &bytes[at + 4..])
}

impl Checksums {
    pub(super) fn open(sb: &[u8], compat: u32, incompat: u32) -> io::Result<Self> {
        let seed = crc32c(!0, &sb[48..64]);
        let kind = match (compat, incompat & 0x18) {
            (0, 0) => Self::None,
            (1, 0) => Self::V1,
            (0, 8) => Self::V2(seed),
            (0, 16) => Self::V3(seed),
            _ => {
                return Err(unsupported(
                    "unsupported or conflicting JBD2 checksum features",
                ));
            }
        };
        if kind.modern() && (sb[80] != 4 || crc_at(!0, &sb[..1024], 252) != be32(sb, 252)) {
            return Err(bad("JBD2 superblock checksum mismatch"));
        }
        Ok(kind)
    }

    pub(super) fn modern(self) -> bool {
        matches!(self, Self::V2(_) | Self::V3(_))
    }

    pub(super) fn update_superblock(self, sb: &mut [u8]) {
        if self.modern() {
            let crc = crc_at(!0, &sb[..1024], 252);
            sb[252..256].copy_from_slice(&crc.to_be_bytes());
        }
    }

    pub(super) fn control(self, block: &[u8]) -> io::Result<&[u8]> {
        if let Self::V2(seed) | Self::V3(seed) = self {
            let at = block.len() - 4;
            if crc_at(seed, block, at) != be32(block, at) {
                return Err(bad("JBD2 descriptor or revoke checksum mismatch"));
            }
            return Ok(&block[..at]);
        }
        Ok(block)
    }

    pub(super) fn payload(self, sequence: u32, tag: &[u8], block: &[u8]) -> bool {
        let crc = |seed| crc32c(crc32c(seed, &sequence.to_be_bytes()), block);
        match self {
            Self::V2(seed) => crc(seed) as u16 == u16::from_be_bytes([tag[4], tag[5]]),
            Self::V3(seed) => crc(seed) == be32(tag, 12),
            _ => true,
        }
    }

    pub(super) fn commit(self, block: &[u8], transaction_crc: u32) -> io::Result<()> {
        let valid = match self {
            Self::None => true,
            Self::V1 => block[12..14] == [1, 4] && transaction_crc == be32(block, 16),
            Self::V2(seed) | Self::V3(seed) => crc_at(seed, block, 16) == be32(block, 16),
        };
        if !valid {
            return Err(bad("JBD2 commit checksum mismatch"));
        }
        Ok(())
    }

    // Linux crc32_be, initialized to ~0, with no final xor.
    pub(super) fn accumulate(self, state: &mut u32, bytes: &[u8]) {
        if self != Self::V1 {
            return;
        }
        const TABLE: [u32; 256] = {
            let mut values = [0; 256];
            let mut i = 0;
            while i < 256 {
                let mut x = (i as u32) << 24;
                let mut j = 0;
                while j < 8 {
                    x = (x << 1) ^ if x >> 31 == 0 { 0 } else { 0x04c11db7 };
                    j += 1;
                }
                values[i] = x;
                i += 1;
            }
            values
        };
        for &byte in bytes {
            *state = (*state << 8) ^ TABLE[(((*state >> 24) as u8) ^ byte) as usize];
        }
    }
}
