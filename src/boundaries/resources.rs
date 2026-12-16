//! Win32 compiled resources. There is no directory, record count or footer.
use crate::View;
use std::io;

const PREFACE: [u8; 32] = [
    0, 0, 0, 0, 32, 0, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0,
];

// A PE resource directory string has a 16-bit length. In a .res header,
// type and name each add a terminator to those code units.
const MAX_HEADER: u64 = 24 + 2 * (65536 * 2);

fn identifier(bytes: &[u8], is_type: bool) -> Option<&[u8]> {
    let units = bytes.as_chunks::<2>().0;
    if units.first()? == &[255, 255] {
        let id = u16::from_le_bytes(*units.get(1)?);
        return (!is_type || id != 0).then_some(&bytes[4..]);
    }
    let count = units.iter().position(|unit| *unit == [0, 0])?;
    if !(1..=65535).contains(&count) {
        return None;
    }
    let text = units[..count].iter().copied().map(u16::from_le_bytes);
    char::decode_utf16(text)
        .all(|c| c.is_ok())
        .then_some(&bytes[2 * count + 2..])
}

fn valid_header(body: &[u8]) -> bool {
    // Type and name precede DWORD padding and 16 bytes of fixed fields.
    let (names, fields) = body.split_at(body.len() - 16);
    let Some(pad) = identifier(names, true).and_then(|rest| identifier(rest, false)) else {
        return false;
    };
    let flags = u16::from_le_bytes([fields[4], fields[5]]);
    matches!(pad, [] | [0, 0]) && flags & !0x1070 == 0
}

pub(super) fn boundary(key: &str, v: &View<'_>) -> io::Result<Option<u64>> {
    if key != "res" || v.len() < 32 {
        return Ok(None);
    }
    let mut start = [0; 32];
    v.read_at(0, &mut start)?;
    if start != PREFACE {
        return Ok(None);
    }
    let mut pos = 32;
    let mut body = Vec::new();
    let mut has_data = false;
    let mut header_budget = 16 << 20;
    while pos < v.len() {
        let left = v.len() - pos;
        if left < 8 {
            // Could be the start of another size pair.
            return Ok(None);
        }
        let mut sizes = [0; 8];
        v.read_at(pos, &mut sizes)?;
        let data = u32::from_le_bytes(sizes[..4].try_into().unwrap()) as u64;
        let header = u32::from_le_bytes(sizes[4..].try_into().unwrap()) as u64;
        if !(32..=MAX_HEADER).contains(&header) || !header.is_multiple_of(4) {
            // An impossible header size is the first evidence of unrelated
            // bytes. A recognizable ordinal suggests a damaged record.
            if left >= 10 {
                let mut marker = [0; 2];
                v.read_at(pos + 8, &mut marker)?;
                if marker == [255, 255] && sizes != [255; 8] {
                    return Ok(None);
                }
            }
            break;
        }
        let padded = data.next_multiple_of(4);
        if header > header_budget || header + padded > left {
            return Ok(None);
        }
        header_budget -= header;
        body.resize(header as usize - 8, 0);
        v.read_at(pos + 8, &mut body)?;
        if data == 0 && header == 32 && body == PREFACE[8..] {
            break; // A separate .res starts here.
        }
        if !valid_header(&body) {
            return Ok(None);
        }
        let mut pad = [0; 3];
        if data != padded {
            v.read_at(pos + header + data, &mut pad[..(padded - data) as usize])?;
            if pad != [0; 3] {
                return Ok(None);
            }
        }
        pos += header + padded;
        has_data |= data > 0;
    }
    Ok(has_data.then_some(pos))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cancel, ImageSource};

    struct Image<'a>(&'a [u8]);
    impl ImageSource for Image<'_> {
        fn read_chunk(&self, pos: u64, dst: &mut [u8]) -> io::Result<usize> {
            dst.copy_from_slice(&self.0[pos as usize..][..dst.len()]);
            Ok(dst.len())
        }
    }

    fn check(bytes: &[u8]) -> Option<u64> {
        let source = Image(bytes);
        let cancel = Cancel::default();
        let v = View::new(&source, 0, bytes.len() as u64, &cancel).unwrap();
        boundary("res", &v).unwrap()
    }

    fn record(names: &[u16], data: &[u8]) -> Vec<u8> {
        let mut out = (data.len() as u32).to_le_bytes().to_vec();
        let header = (24 + 2 * names.len()).next_multiple_of(4);
        out.extend((header as u32).to_le_bytes());
        out.extend(names.iter().flat_map(|unit| unit.to_le_bytes()));
        out.resize(header - 12, 0);
        out.extend([0x30, 0x10, 9, 4]);
        out.resize(header, 0);
        out.extend(data);
        out.resize(out.len().next_multiple_of(4), 0);
        out
    }

    fn single() -> Vec<u8> {
        let mut out = PREFACE.to_vec();
        out.extend(record(&[65535, 10, 65535, 1], b"hi!"));
        out
    }

    #[test]
    fn ordinal_and_named_resources() {
        // GNU windres 2.44, little-endian Win32, language 0x409.
        let mut out = PREFACE.to_vec();
        out.extend(record(&[66, 65, 82, 0, 70, 79, 79, 0], b"hi?"));
        out.extend(record(&[65535, 10, 83, 79, 85, 78, 68, 0], b"hi..."));
        out.extend(record(&[65535, 10, 65535, 1], b"hi!"));
        out.extend(record(&[65535, 10, 65535, 3], b"hi"));
        assert_eq!(check(&out), Some(196));
        for tail in [&b"other file"[..], &[0; 512], &[255; 512], &single()] {
            let mut joined = out.clone();
            joined.extend(tail);
            assert_eq!(check(&joined), Some(196));
        }
    }

    #[test]
    fn no_partial_record() {
        let mut out = single();
        for end in 0..out.len() {
            assert_eq!(check(&out[..end]), None, "at {end}");
        }
        assert_eq!(check(&out), Some(68));
        out.extend(record(&[65535, 10, 0xd801, 0xdc00, 0], b"bytes"));
        for end in 69..out.len() {
            assert_eq!(check(&out[..end]), None, "at {end}");
        }
        assert_eq!(check(&out), Some(out.len() as u64));
        for i in [68, 72, 81, 83, 86, 92] {
            let mut bad = out.clone();
            bad[i] ^= 0xff;
            assert_eq!(check(&bad), None, "changed {i}");
        }
    }

    #[test]
    fn malformed_resource() {
        for i in [0, 15, 31, 35, 36, 42, 52, 67] {
            let mut bad = single();
            if i == 42 {
                bad[i] = 0;
            } else {
                bad[i] ^= 0xff;
            }
            assert_eq!(check(&bad), None, "changed {i}");
        }
        let mut empty = PREFACE.to_vec();
        empty.extend(record(&[65535, 10, 65535, 1], b""));
        assert_eq!(check(&empty), None);
        let mut bad = single();
        bad.extend(record(&[65535, 10, 65, 66], b"missing terminator"));
        assert_eq!(check(&bad), None);
    }

    #[test]
    fn propagates_cancellation() {
        let out = single();
        let source = Image(&out);
        let cancel = Cancel::default();
        let view = View::new(&source, 0, out.len() as u64, &cancel).unwrap();
        cancel.cancel();
        assert_eq!(
            boundary("res", &view).unwrap_err().kind(),
            io::ErrorKind::Other
        );
    }
}
