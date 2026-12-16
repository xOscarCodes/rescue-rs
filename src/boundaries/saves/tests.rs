use super::*;
use crate::{Cancel, ImageSource};
use flate2::{Compression, write::ZlibEncoder};
use std::io::Write;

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

fn exact(key: &str, data: &[u8]) {
    let mut with_tail = data.to_vec();
    with_tail.extend(b"other file");
    assert_eq!(check(key, &with_tail), Some(data.len() as u64));
    for i in 0..data.len() {
        assert_eq!(check(key, &data[..i]), None, "{key} cut at {i}");
    }
}

fn world(version: u32) -> Vec<u8> {
    let mut d = version.to_le_bytes().to_vec();
    d.extend(b"relogic\x02");
    d.resize(24, 0);
    let modern = version >= 225;
    let header = if modern { 74 } else { 70 };
    d.extend(if modern { 11u16 } else { 10u16 }.to_le_bytes());
    let mut offsets = vec![header, 300, 380, 400, 410, 420, 430, 440];
    if modern {
        offsets.extend([450, 460, 470]);
    } else {
        offsets.extend([470, 0]);
    }
    for n in offsets {
        d.extend((n as u32).to_le_bytes());
    }
    d.extend([12, 0, 0, 0]);
    let mut name = vec![0x80, 1];
    name.extend("é".repeat(64).as_bytes());
    d.extend(&name);
    d.extend(b"\x03abc");
    d.extend([0; 24]);
    d.extend(45678u32.to_le_bytes());
    d.extend([0; 16]);
    d.extend(5u32.to_le_bytes());
    d.extend(10u32.to_le_bytes());
    d.resize(470, 0);
    d.push(1);
    d.extend(name);
    d.extend(45678u32.to_le_bytes());
    d
}

#[test]
fn world_sections_and_signoff() {
    for version in [194, 225, 255, 279] {
        exact("wld", &world(version));
    }
    let d = world(279);
    for i in [11, 24, 26, 35, 70, 74, 470, 480, d.len() - 1] {
        let mut bad = d.clone();
        bad[i] ^= 0xff;
        assert_eq!(check("wld", &bad), None, "changed {i}");
    }
    for ty in [1, 3] {
        let mut bad = d.clone();
        bad[11] = ty;
        assert_eq!(check("wld", &bad), None);
    }
}

fn save(codec: u16, block: &[u8], expanded: u32) -> Vec<u8> {
    let mut d = b"TESV_SAVEGAME".to_vec();
    d.extend(55u32.to_le_bytes());
    d.extend(12u32.to_le_bytes());
    d.extend(4u32.to_le_bytes());
    d.extend(b"\x03\0Lee");
    d.extend(7u32.to_le_bytes());
    d.extend(b"\x01\0A\x01\0B\x02\0CD");
    d.extend([0; 18]);
    d.extend(4u32.to_le_bytes());
    d.extend(2u32.to_le_bytes());
    d.extend(codec.to_le_bytes());
    d.extend([0; 32]);
    d.extend(expanded.to_le_bytes());
    d.extend((block.len() as u32).to_le_bytes());
    d.extend(block);
    d
}

#[test]
fn skyrim_lz4() {
    // One literal, a 122-byte match at distance one, then five literals.
    let block = b"\x1fX\x01\0\x67\x50abcde";
    let d = save(2, block, 128);
    exact("ess", &d);
    for i in [13, 17, 25, 62, 70, 104, 108, 114, 116] {
        let mut bad = d.clone();
        bad[i] ^= 0xff;
        assert_eq!(check("ess", &bad), None, "changed {i}");
    }
    let mut extra = block.to_vec();
    extra.push(0);
    assert_eq!(check("ess", &save(2, &extra, 128)), None);
    let mut raw = vec![0xf0, 113];
    raw.extend([0; 128]);
    exact("ess", &save(2, &raw, 128));
}

#[test]
fn skyrim_zlib() {
    let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
    z.write_all(&[1; 65536]).unwrap();
    let mut encoded = z.finish().unwrap();
    exact("ess", &save(1, &encoded, 65536));
    assert_eq!(check("ess", &save(1, &encoded, 65535)), None);
    encoded.push(0);
    assert_eq!(check("ess", &save(1, &encoded, 65536)), None);
    encoded.pop();
    encoded[5] ^= 1;
    assert_eq!(check("ess", &save(1, &encoded, 65536)), None);
}

#[test]
fn propagates_read_errors() {
    let bytes = world(279);
    let source = Memory(&bytes);
    let cancel = Cancel::default();
    let v = View::new(&source, 0, bytes.len() as u64, &cancel).unwrap();
    cancel.cancel();
    assert_eq!(
        boundary("wld", &v).unwrap_err().kind(),
        io::ErrorKind::Other
    );
}
