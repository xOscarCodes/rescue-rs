//! HFS, HFS+ and HFSX fixtures with independent allocation and B-tree records.
pub const BASE: usize = 3 * 512;
pub const LEN: usize = 64 * 4096;
pub const PRIMARY: usize = BASE + 1024;
pub const BACKUP: usize = BASE + LEN - 1024;

pub fn p16(b: &mut [u8], at: usize, x: u16) {
    b[at..at + 2].copy_from_slice(&x.to_be_bytes());
}

pub fn p32(b: &mut [u8], at: usize, x: u32) {
    b[at..at + 4].copy_from_slice(&x.to_be_bytes());
}

fn tree(b: &mut [u8], catalog: bool, node_size: u16) {
    b[8] = 1; // header node
    p16(b, 10, 3);
    if catalog {
        p16(b, 14, 1);
        p32(b, 16, 1);
        p32(b, 20, 2);
        p32(b, 24, 1);
        p32(b, 28, 1);
    }
    p16(b, 32, node_size);
    p32(b, 36, if catalog { 2 } else { 1 });
}

pub fn fixture(signature: &[u8]) -> Vec<u8> {
    let mut b = vec![0; BASE + LEN + 1031];
    b[..BASE].fill(0x75);
    b[BASE + LEN..].fill(0x4d);
    let v = &mut b[BASE..BASE + LEN];
    let h = &mut v[1024..1536];
    h[..signature.len()].copy_from_slice(signature);

    if signature == b"BD" {
        p32(h, 2, 0xdeadbeef);
        p16(h, 14, 3); // bitmap
        p16(h, 18, 506);
        p32(h, 20, 512);
        p16(h, 28, 4);
        p16(h, 34, 503);
        h[36..40].copy_from_slice(b"\x03Mac");
        p32(h, 130, 512);
        p16(h, 136, 1); // extent tree at allocation block 0
        p32(h, 146, 1024);
        p16(h, 150, 1); // catalog at 1..3
        p16(h, 152, 2);
        v[3 * 512] = 0xe0;
        tree(&mut v[4 * 512..], false, 512);
        tree(&mut v[5 * 512..], true, 512);
    } else {
        p32(h, 16, 0xdeadbeef);
        p32(h, 40, 4096);
        p32(h, 44, 64);
        p32(h, 48, 58);
        for (at, first, blocks) in [(112, 1u32, 1u32), (192, 2, 1), (272, 3, 2)] {
            p32(h, at + 4, blocks * 4096);
            p32(h, at + 12, blocks);
            p32(h, at + 16, first);
            p32(h, at + 20, blocks);
        }
        v[4096] = 0xf8;
        v[4096 + 7] = 1;
        tree(&mut v[2 * 4096..], false, 4096);
        tree(&mut v[3 * 4096..], true, 4096);
    }
    v.copy_within(1024..1536, LEN - 1024);
    b
}
