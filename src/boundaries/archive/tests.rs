use super::*;
use crate::{Cancel, ImageSource};
use flate2::{Compression, write::ZlibEncoder};
use sha2::{Digest, Sha256};
use std::io::Write;

struct Memory<'a>(&'a [u8]);
impl ImageSource for Memory<'_> {
    fn read_chunk(&self, at: u64, buf: &mut [u8]) -> io::Result<usize> {
        let start = at as usize;
        buf.copy_from_slice(&self.0[start..start + buf.len()]);
        Ok(buf.len())
    }
}

fn check(key: &str, data: &[u8]) -> Option<u64> {
    let cancel = Cancel::default();
    let input = Memory(data);
    let v = View::new(&input, 0, data.len() as u64, &cancel).unwrap();
    match boundary(key, &v) {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => None,
        other => other.unwrap(),
    }
}

fn exact(key: &str, data: &[u8]) {
    let mut padded = data.to_vec();
    padded.extend(b"unrelated tail");
    assert_eq!(check(key, &padded), Some(data.len() as u64), "{key}");
    assert_eq!(check(key, &data[..data.len() - 1]), None, "{key}");
}

#[test]
fn apple_entry_table() {
    let mut d = b"\0\x05\x16\x07\0\x02\0\0".to_vec();
    d.extend([0; 16]);
    d.extend(2u16.to_be_bytes());
    for n in [2u32, 54, 6, 9, 50, 4] {
        d.extend(n.to_be_bytes());
    }
    d.extend([0; 10]);
    exact("apple", &d);
    d[33] -= 1;
    assert_eq!(check("apple", &d), None);
}

#[test]
fn runs_and_tokens() {
    let mut vox = b"#binvox 1\ndim 2 3 4\ntranslate 0 0 0\nscale 1\ndata\n\0\x10\x01\x08".to_vec();
    exact("binvox", &vox);
    *vox.last_mut().unwrap() = 9;
    assert_eq!(check("binvox", &vox), None);
    let mut cp = b"SZDD\x88\xf0\x27\x33Ax\x07\0\0\0\x03ab\0\x02".to_vec();
    exact("cp", &cp);
    cp[10] = 6;
    assert_eq!(check("cp", &cp), None);
}

#[test]
fn kdbx4_public_header_and_block_framing() {
    let mut d = b"\x03\xd9\xa2\x9a\x67\xfb\x4b\xb5\x01\0\x04\0".to_vec();
    for (id, size) in [(2, 16u32), (3, 4), (4, 32), (7, 12), (11, 8)] {
        d.push(id);
        d.extend(size.to_le_bytes());
        d.resize(d.len() + size as usize, 0);
    }
    d.extend(b"\0\x04\0\0\0\r\n\r\n");
    let header = d.len();
    d.extend(Sha256::digest(&d));
    d.extend([0; 32]); // Opaque authentication tag.
    for size in [24u32, 16, 0] {
        d.extend([0; 32]);
        d.extend(size.to_le_bytes());
        d.resize(d.len() + size as usize, 0x2a);
    }
    exact("kdbx", &d);
    for i in [10, 13, header, header + 96, d.len() - 1] {
        d[i] ^= 0x80;
        assert_eq!(check("kdbx", &d), None);
        d[i] ^= 0x80;
    }
}

#[test]
fn tracker_patterns_and_samples() {
    let mut d = vec![0; 192];
    d[..4].copy_from_slice(b"IMPM");
    d[32] = 1;
    d[36] = 1;
    d[38] = 1;
    d[43] = 2;
    d.push(0);
    d.extend(201u32.to_le_bytes());
    d.extend(281u32.to_le_bytes());
    let mut sample = [0; 80];
    sample[..4].copy_from_slice(b"IMPS");
    sample[18] = 1;
    sample[48] = 8;
    sample[72..76].copy_from_slice(&305u32.to_le_bytes());
    d.extend(sample);
    d.extend(b"\x10\0\x10\0\0\0\0\0");
    d.extend([0; 16]);
    d.extend(b"\x06\0abcdef");
    exact("it", &d);
    d[201 + 18] = 9;
    exact("it", &d);
    d[305] = 0;
    assert_eq!(check("it", &d), None);
}

#[test]
fn plist_beyond_first_search_window() {
    let mut d = b"bplist00\x4f\x12\x01\0\0\0".to_vec();
    d.resize(d.len() + (16 << 20), 0);
    let table = d.len() as u64;
    d.extend(8u32.to_be_bytes());
    d.extend([0; 6]);
    d.extend([4, 1]);
    d.extend(1u64.to_be_bytes());
    d.extend(0u64.to_be_bytes());
    d.extend(table.to_be_bytes());
    exact("plist", &d);
    d[table as usize + 3] = 7;
    assert_eq!(check("plist", &d), None);
}

fn compress(data: &[u8]) -> Vec<u8> {
    let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
    z.write_all(data).unwrap();
    z.finish().unwrap()
}

#[test]
fn xar_heap_and_invalid_toc() {
    let build = |offset: &str| {
        let toc = format!(
            "<xar><toc><checksum><offset>0</offset><size>20</size></checksum><file><data><offset>{offset}</offset><length>6</length><size>55</size></data></file></toc></xar>"
        );
        let compressed = compress(toc.as_bytes());
        let mut d = b"xar!\0\x1c\0\x01".to_vec();
        d.extend((compressed.len() as u64).to_be_bytes());
        d.extend((toc.len() as u64).to_be_bytes());
        d.extend(1u32.to_be_bytes());
        d.extend(compressed);
        d.extend([0; 26]);
        d
    };
    let mut d = build("20");
    exact("xar", &d);
    d[28] ^= 0xff;
    assert_eq!(check("xar", &d), None);
    assert_eq!(check("xar", &build("18446744073709551615")), None);
    assert_eq!(check("xar", &build("unknown")), None);
    assert_eq!(check("xar", &build("2&#48;")), None);
    assert_eq!(check("xar", &build("2<x>0</x>")), None);
}

#[test]
fn matlab_matrix_stream() {
    for little in [true, false] {
        let mut d = vec![0; 128];
        d[..7].copy_from_slice(b"MATLAB ");
        d[124..].copy_from_slice(if little { b"\0\x01IM" } else { b"\x01\0MI" });
        let word = if little {
            u32::to_le_bytes
        } else {
            u32::to_be_bytes
        };
        let mut matrix = Vec::new();
        for n in [14, 56, 6, 8, 6, 0, 5, 8, 1, 1, 1, 0, 9, 8, 0, 0] {
            matrix.extend(word(n));
        }
        d.extend(&matrix);
        exact("mat", &d);
        let compressed = compress(&matrix);
        d.extend(word(15));
        d.extend(word(compressed.len() as u32));
        d.extend(compressed);
        exact("mat", &d);
        *d.last_mut().unwrap() ^= 1;
        assert_eq!(check("mat", &d), None);
    }
}

#[test]
fn cancellation_and_limits() {
    let cancel = Cancel::default();
    cancel.cancel();
    let bytes = [0; 512];
    let source = Memory(&bytes);
    let v = View::new(&source, 0, 512, &cancel).unwrap();
    for key in ["apple", "it", "plist", "kdbx", "mat", "xar", "binvox", "cp"] {
        assert_eq!(boundary(key, &v).unwrap_err().kind(), io::ErrorKind::Other);
    }
    assert_eq!(
        check(
            "binvox",
            b"#binvox 1\ndim 4294967295 4294967295 4294967295\n"
        ),
        None
    );
    assert_eq!(check("cp", b"SZDD\x88\xf0\x27\x33Ax\xff\xff\xff\xff"), None);
    let mut d = b"xar!\0\x1c\0\x01".to_vec();
    d.extend([255; 16]);
    d.extend([0; 4]);
    assert_eq!(check("xar", &d), None);
}
