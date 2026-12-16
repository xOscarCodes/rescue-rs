//! Decode one NTFS LZNT1 compression unit, resetting the dictionary every 4 KiB.
use super::{bad, le16};
use std::io;

pub(super) fn unpack(mut input: &[u8], output: &mut [u8]) -> io::Result<()> {
    for dst in output.chunks_mut(4096) {
        if input.len() < 2 {
            return Err(bad("missing LZNT1 chunk"));
        }
        let header = le16(input, 0);
        let len = 1 + (header & 0xfff) as usize;
        if header & 0x7000 != 0x3000 || input.len() < 2 + len {
            return Err(bad("invalid LZNT1 header"));
        }
        let mut chunk = &input[2..2 + len];
        input = &input[2 + len..];
        if header & 0x8000 == 0 {
            if len < dst.len() {
                return Err(bad("short literal LZNT1 chunk"));
            }
            dst.copy_from_slice(&chunk[..dst.len()]);
            continue;
        }
        let mut pos = 0;
        while pos < dst.len() {
            let Some((&flags, rest)) = chunk.split_first() else {
                return Err(bad("short LZNT1 chunk"));
            };
            chunk = rest;
            for bit in 0..8 {
                if pos == dst.len() {
                    break;
                }
                if flags & (1 << bit) == 0 {
                    let Some((&literal, rest)) = chunk.split_first() else {
                        return Err(bad("short LZNT1 literal"));
                    };
                    dst[pos] = literal;
                    pos += 1;
                    chunk = rest;
                } else {
                    if chunk.len() < 2 {
                        return Err(bad("short LZNT1 phrase"));
                    }
                    let token = le16(chunk, 0) as usize;
                    chunk = &chunk[2..];
                    let mut shift = 12;
                    while pos > 1 << (16 - shift) {
                        shift -= 1;
                    }
                    let back = 1 + (token >> shift);
                    let count = 3 + (token & ((1 << shift) - 1));
                    if back > pos || pos + count > 4096 {
                        return Err(bad("invalid LZNT1 back reference"));
                    }
                    for i in pos..(pos + count).min(dst.len()) {
                        dst[i] = dst[i - back];
                    }
                    pos = (pos + count).min(dst.len());
                }
            }
        }
    }
    Ok(())
}
