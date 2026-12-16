use super::*;
use crate::{Cancel, ImageSource};

struct Memory<'a>(&'a [u8]);
impl ImageSource for Memory<'_> {
    fn read_chunk(&self, pos: u64, dst: &mut [u8]) -> io::Result<usize> {
        dst.copy_from_slice(&self.0[pos as usize..][..dst.len()]);
        Ok(dst.len())
    }
}

fn check(key: &str, bytes: &[u8]) -> Option<u64> {
    let source = Memory(bytes);
    let cancel = Cancel::default();
    let v = View::new(&source, 0, bytes.len() as u64, &cancel).unwrap();
    match boundary(key, &v) {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => None,
        other => other.unwrap(),
    }
}

fn seal(p: &mut [u8]) {
    p[5] = 2;
    let sum = checksum(&p[..PAGE]);
    p[60..64].copy_from_slice(&sum.to_le_bytes());
}
fn header(id: u8) -> Vec<u8> {
    let mut p = vec![0u8; 16 * PAGE];
    p[0..2].copy_from_slice(&[1, 15]);
    p[22] = id;
    p[24] = 99;
    p[30] = 189;
    p[36] = id;
    p[PAGE - 2] = 96;
    let r = &mut p[96..];
    r[..4].copy_from_slice(&[48, 0, 8, 0]);
    r[8] = 23;
    r[13] = 22;
    for i in 0..22 {
        r[15 + 2 * i] = [75, 75, 77, 79, 83, 87].get(i).copied().unwrap_or(91);
    }
    r[59] = 1;
    r[75] = id;
    r[77] = 2 - id;
    r[79] = 16;
    seal(&mut p);
    p
}

fn verify(key: &str, b: &[u8]) {
    let mut tail = b.to_vec();
    tail.extend([8; 123]);
    assert_eq!(check(key, &tail), Some(b.len() as u64));
    for end in [0, 96, PAGE - 1, PAGE, b.len() - 1] {
        assert_eq!(check(key, &b[..end]), None);
    }
}

#[test]
fn catalog_matches_active_slot() {
    let mut b = header(1);
    let boot = &mut b[9 * PAGE..];
    boot[..2].copy_from_slice(&[1, 13]);
    boot[32] = 9;
    boot[36] = 1;
    seal(boot);
    let cat = &mut b[11 * PAGE..];
    cat[..2].copy_from_slice(&[1, 1]);
    cat[6] = 1;
    cat[22] = 1;
    cat[24] = 24;
    cat[30..32].copy_from_slice(&346u16.to_le_bytes());
    cat[32] = 11;
    cat[36] = 1;
    cat[PAGE - 2] = 96;
    cat[96..100].copy_from_slice(&[48, 0, 248, 0]);
    for i in [100, 104, 108] {
        cat[i] = 1
    }
    cat[118] = 16;
    cat[344] = 31;
    seal(cat);
    verify("mdf", &b);
    b[11 * PAGE + 118] = 8;
    seal(&mut b[11 * PAGE..]);
    assert_eq!(check("mdf", &b), None);
}

#[test]
fn exact_vlf_chain() {
    let mut b = header(2);
    for (page, n) in [(1, 7), (8, 8)] {
        let h = &mut b[page * PAGE..];
        h[0] = 0xab;
        h[2] = 5;
        h[16..24].copy_from_slice(&((n * PAGE) as u64).to_le_bytes());
        h[24..32].copy_from_slice(&((page * PAGE) as u64).to_le_bytes());
    }
    verify("ldf", &b);
    for i in [60, PAGE + 16, PAGE + 24, 8 * PAGE + 16, 8 * PAGE + 24] {
        let mut bad = b.clone();
        bad[i] ^= 1;
        assert_eq!(check("ldf", &bad), None);
    }
    for i in [96 + 15, 96 + 79, PAGE - 2] {
        let mut bad = b.clone();
        bad[i] ^= 1;
        seal(&mut bad);
        assert_eq!(check("ldf", &bad), None);
    }
}

#[test]
fn torn_markers_cover_slot_directory() {
    let mut p = header(1);
    p[5] = 1;
    p[60..64].copy_from_slice(&1u32.to_le_bytes());
    for j in 2..=16 {
        p[j * 512 - 1] = 1
    }
    let mut bad = p.clone();
    bad[1023] = 2;
    assert_eq!(file_pages(&mut bad, 1), None);
    assert_eq!(file_pages(&mut p, 1), Some(16));
}
