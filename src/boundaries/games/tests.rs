use super::*;
use crate::{Cancel, ImageSource};

struct Memory<'a>(&'a [u8]);
impl ImageSource for Memory<'_> {
    fn read_chunk(&self, pos: u64, dst: &mut [u8]) -> io::Result<usize> {
        dst.copy_from_slice(&self.0[pos as usize..][..dst.len()]);
        Ok(dst.len())
    }
}

fn check(key: &str, data: &[u8]) -> Option<u64> {
    let source = Memory(data);
    let cancel = Cancel::default();
    let view = View::new(&source, 0, data.len() as u64, &cancel).unwrap();
    match boundary(key, &view) {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => None,
        result => result.unwrap(),
    }
}

fn exact(key: &str, data: &[u8]) {
    let mut with_tail = data.to_vec();
    with_tail.extend(b"next file");
    assert_eq!(check(key, &with_tail), Some(data.len() as u64));
    for i in 0..data.len() {
        assert_eq!(check(key, &data[..i]), None, "{key} cut at {i}");
    }
}

fn put(data: &mut [u8], pos: usize, value: u32) {
    data[pos..pos + 4].copy_from_slice(&value.to_le_bytes());
}

#[test]
fn classic_index_and_holes() {
    for (minor, index_minor, width) in [(0, 0, 20), (1, 1, 20), (1, 2, 24)] {
        let mut d = vec![0; 110 + width];
        d[..4].copy_from_slice(b"DBPF");
        for (pos, value) in [
            (4, 1),
            (8, minor),
            (32, 7),
            (36, 1),
            (40, 98),
            (44, width as u32),
            (48, 1),
            (52, 98 + width as u32),
            (56, 8),
            (60, index_minor),
            (98 + width - 8, 106 + width as u32),
            (98 + width - 4, 4),
            (98 + width, 96),
            (102 + width, 2),
        ] {
            put(&mut d, pos, value);
        }
        exact("maxis", &d);
        for pos in [
            4,
            8,
            32,
            36,
            40,
            44,
            48,
            52,
            56,
            60,
            98 + width - 8,
            98 + width - 4,
            98 + width,
            102 + width,
        ] {
            let mut bad = d.clone();
            put(&mut bad, pos, u32::MAX);
            assert_eq!(check("maxis", &bad), None, "offset {pos}");
        }
    }
}

#[test]
fn shared_index_fields_and_stored_sizes() {
    let mut d = vec![0; 164];
    d[..4].copy_from_slice(b"DBPF");
    // Two resources in reverse order, sharing three ID fields.
    for (pos, value) in [
        (4, 2),
        (36, 2),
        (44, 56),
        (60, 3),
        (64, 108),
        (108, 7),
        (128, 100),
        (132, 0x8000_0008),
        (136, 80),
        (140, 0x1ffff),
        (148, 96),
        (152, 0x8000_0004),
        (156, 4),
        (160, 0x10000),
    ] {
        put(&mut d, pos, value);
    }
    exact("maxis", &d);
    for (pos, value) in [
        (36, 0),
        (64, 104),
        (108, 15),
        (128, 99),
        (132, 7),
        (148, 95),
        (156, 5),
    ] {
        let mut bad = d.clone();
        put(&mut bad, pos, value);
        assert_eq!(check("maxis", &bad), None);
    }
}

#[test]
fn compressed_score() {
    // Synthetic three-sector BCFS with score.gpif in sector 2, compressed
    // using literal triples and distance/length pairs for zero runs.
    let mut score = [
        66, 67, 70, 90, 4, 48, 0, 0, 104, 72, 104, 205, 76, 0, 1, 128, 0, 0, 48, 0, 0, 6, 0, 0, 1,
        69, 90, 148, 182, 20, 91, 133, 11, 128, 80, 92, 129, 64, 186, 1, 64, 93, 128, 80, 11, 191,
        251, 255, 88, 16, 0, 3, 0, 115, 99, 109, 238, 76, 172, 185, 157, 193, 180, 179, 0, 48, 0,
        0, 6, 0, 0, 1, 63, 232, 239, 83, 158, 195, 143, 71, 118, 14, 0, 0, 192, 0, 0, 24, 0, 0, 19,
        0, 0, 0, 96, 0, 0, 19, 110, 134, 117, 24, 236, 24, 119, 6, 15, 0, 96, 121, 1, 128, 244, 1,
        128, 123, 0, 96, 15, 90, 222, 182, 207, 17, 212, 26, 74, 49, 123, 62, 0, 0, 96, 0, 0, 19,
        182, 138, 181, 41, 108, 40, 183, 10, 23, 0, 160, 185, 2, 129, 116, 2, 128, 187, 0, 160, 23,
        115, 246, 126, 128,
    ];
    exact("gpx", &score);
    score[8] = 0x80; // impossible zero-width copy
    assert_eq!(check("gpx", &score), None);
}
