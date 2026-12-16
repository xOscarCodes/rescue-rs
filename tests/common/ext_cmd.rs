// Synthetic ext2 geometry for group selection, with distinct 8×6 bitmaps.
pub fn bmp() -> [u8; 198] {
    let mut bmp = [0; 198];
    bmp[..2].copy_from_slice(b"BM");
    for (offset, n) in [
        (2, 198),
        (10, 54),
        (14, 40),
        (18, 8),
        (22, 6),
        (26, 1),
        (28, 24),
        (34, 144),
    ] {
        bmp[offset] = n;
    }
    for (i, b) in bmp[54..].iter_mut().enumerate() {
        *b = (i % 48) as u8;
    }
    bmp
}

pub const GROUP: usize = 256 * 1024;

pub fn volume() -> Vec<u8> {
    let mut b = vec![0; 1024 + 3 * GROUP];
    for (i, value) in [
        (0, 48u32),
        (4, 769),
        (20, 1),
        (32, 256),
        (36, 256),
        (40, 16),
        (56, 0xef53),
        (76, 1),
        (84, 11),
        (88, 128),
    ] {
        b[1024 + i..1028 + i].copy_from_slice(&value.to_le_bytes());
    }
    for group in 0..3 {
        for (at, tag) in [(4096, 1), (6656, 11)] {
            let pos = 1024 + group * GROUP + at;
            let mut file = bmp();
            file[197] = tag + group as u8;
            b[pos..pos + file.len()].copy_from_slice(&file);
        }
    }
    b
}
