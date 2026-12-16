//! FAT-family boot fixtures for repair and read-only backup access.
pub const BLOCKS: usize = 128;
pub const SS: usize = 512;

pub fn put16(b: &mut [u8], i: usize, x: usize) {
    b[i..i + 2].copy_from_slice(&(x as u16).to_le_bytes());
}
pub fn put32(b: &mut [u8], i: usize, x: usize) {
    b[i..i + 4].copy_from_slice(&(x as u32).to_le_bytes());
}
pub fn put64(b: &mut [u8], i: usize, x: u64) {
    b[i..i + 8].copy_from_slice(&x.to_le_bytes());
}

pub fn fat32(ss: usize, backup: usize) -> Vec<u8> {
    let mut d = vec![0; BLOCKS * ss];
    d[..11].copy_from_slice(b"\xeb\x58\x90MSWIN4.1");
    put16(&mut d, 11, ss);
    d[13] = 1;
    put16(&mut d, 14, 48);
    d[16] = 2;
    d[21] = 0xf8;
    put32(&mut d, 32, BLOCKS);
    put32(&mut d, 36, 1);
    put32(&mut d, 44, 2);
    put16(&mut d, 48, 1);
    put16(&mut d, 50, backup);
    d[66] = 0x29;
    put32(&mut d, 67, 0x1234);
    d[82..90].copy_from_slice(b"FAT32   ");
    put16(&mut d, 510, 0xaa55);
    for sector in [48, 49] {
        put32(&mut d, ss * sector, 0x0fff_fff8);
        put32(&mut d, ss * sector + 4, 0x0fff_ffff);
        put32(&mut d, ss * sector + 8, 0x0fff_ffff);
    }
    d.copy_within(0..ss, backup * ss);
    // Free-space hints can differ legitimately. Preserve both.
    for (at, free) in [(ss, 42), ((backup + 1) * ss, 77)] {
        put32(&mut d, at, 0x4161_5252);
        put32(&mut d, at + 484, 0x6141_7272);
        put32(&mut d, at + 488, free);
        put32(&mut d, at + 508, 0xaa55_0000);
    }
    d
}

pub fn exfat_checksum(d: &mut [u8], ss: usize) {
    let mut value = 0u32;
    for i in (0..106).chain(108..112).chain(113..11 * ss) {
        value = value.rotate_right(1).wrapping_add(u32::from(d[i]));
    }
    for i in (11 * ss..12 * ss).step_by(4) {
        put32(d, i, value as usize);
    }
}

pub fn exfat(ss: usize) -> Vec<u8> {
    let mut d = vec![0; BLOCKS * ss];
    d[..11].copy_from_slice(b"\xeb\x76\x90EXFAT   ");
    put64(&mut d, 72, BLOCKS as u64);
    put32(&mut d, 80, 24);
    put32(&mut d, 84, 1);
    put32(&mut d, 88, 25);
    put32(&mut d, 92, BLOCKS - 25);
    put32(&mut d, 96, 3);
    put32(&mut d, 100, 0x1234);
    put16(&mut d, 104, 0x100);
    d[108] = ss.ilog2() as u8;
    d[110] = 1;
    d[112] = 10;
    put16(&mut d, 510, 0xaa55);
    for n in 1..=8 {
        d[n * ss] = n as u8;
        put32(&mut d, (n + 1) * ss - 4, 0xaa55_0000);
    }
    exfat_checksum(&mut d, ss);
    d.copy_within(0..12 * ss, 12 * ss);
    put32(&mut d, 24 * ss, 0xffff_fff8);
    d[24 * ss + 4..24 * ss + 16].fill(0xff);
    d
}
