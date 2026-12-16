use super::*;
use crate::{Cancel, ImageSource};

struct Memory<'a>(&'a [u8]);
impl ImageSource for Memory<'_> {
    fn read_chunk(&self, at: u64, out: &mut [u8]) -> io::Result<usize> {
        let pos = at as usize;
        out.copy_from_slice(&self.0[pos..pos + out.len()]);
        Ok(out.len())
    }
}

fn check(bytes: &[u8]) -> Option<u64> {
    let source = Memory(bytes);
    let cancel = Cancel::default();
    let v = View::new(&source, 0, bytes.len() as u64, &cancel).unwrap();
    match boundary("pyc", &v) {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => None,
        other => other.unwrap(),
    }
}

fn exact(bytes: &[u8]) {
    let mut d = bytes.to_vec();
    d.extend(b"arbitrary suffix");
    assert_eq!(check(&d), Some(bytes.len() as u64));
    assert_eq!(check(&bytes[..bytes.len() - 1]), None);
}

// Hand-built modules exercise the field layouts independently of the
// host interpreter. Instruction bytes are only measured by the parser.
fn module(magic: u16, version: u16, constants: &[u8]) -> Vec<u8> {
    let mut d = magic.to_le_bytes().to_vec();
    d.extend(b"\r\n");
    d.resize(
        if version >= 307 {
            16
        } else if version >= 303 {
            12
        } else {
            8
        },
        0,
    );
    d.push(b'c');
    let width = if version < 203 { 2 } else { 4 };
    let fields = match version {
        ..=207 => 4,
        308..=310 => 6,
        _ => 5,
    };
    d.resize(d.len() + fields * width, 0);
    d.extend(b"s\x02\0\0\0XX");
    d.extend(constants);
    d.extend(b"(\0\0\0\0(\0\0\0\0");
    if version >= 311 {
        d.extend(b"s\0\0\0\0");
    } else if version >= 201 {
        d.extend(b"(\0\0\0\0(\0\0\0\0");
    }
    for _ in 0..if version >= 311 { 3 } else { 2 } {
        d.push(if version >= 300 { b'u' } else { b's' });
        d.extend(b"\x01\0\0\0x");
    }
    d.resize(d.len() + width, 0);
    d.extend(b"s\0\0\0\0");
    if version >= 311 {
        d.extend(b"s\0\0\0\0");
    }
    d
}

#[test]
fn classic_and_modern_code_layouts() {
    for (magic, v) in [
        (20121, 105),
        (50428, 106),
        (50823, 200),
        (60202, 201),
        (60717, 202),
        (62011, 203),
        (62061, 204),
        (62131, 205),
        (62161, 206),
        (62211, 207),
        (3131, 300),
        (3151, 301),
        (3180, 302),
        (3230, 303),
        (3310, 304),
        (3350, 305),
        (3351, 305),
        (3379, 306),
        (3394, 307),
        (3413, 308),
        (3425, 309),
        (3439, 310),
        (3495, 311),
        (3531, 312),
        (3571, 313),
        (3627, 314),
    ] {
        let d = module(magic, v, b"(\x01\0\0\0N");
        exact(&d);
        for i in 0..d.len() {
            assert_eq!(check(&d[..i]), None, "{magic} truncated at {i}");
        }
    }
}

#[test]
fn constants_and_backreferences() {
    exact(&module(62211, 207, b"(\x02\0\0\0t\x01\0\0\0xR\0\0\0\0"));
    let mut d = module(3439, 310, b")\x02\xda\x01xr\0\0\0\0");
    d[4] = 3;
    exact(&d);
    d[4] = 4;
    assert_eq!(check(&d), None);
    exact(&module(3627, 314, b")\x01:NNN"));
    for bad in [
        &b")\x01:NNN"[..],
        b")\x01r\0\0\0\0",    // no saved object
        b"\xa9\x01r\0\0\0\0", // incomplete target
        b")\x01l\0\0\0\x80",  // minimum signed digit count
        b"(\xff\xff\xff\x7f",
        b")\x01s\xff\xff\xff\xff",
        b")\x01?",
        b"s\0\0\0\0", // constants must be a tuple
    ] {
        assert_eq!(check(&module(3531, 312, bad)), None);
    }
}

#[test]
fn bounded_depth_counts_and_cancellation() {
    let mut items = b")\x01".repeat(100);
    items.push(b'N');
    assert_eq!(check(&module(3495, 311, &items)), None);
    let mut items = b"(".to_vec();
    items.extend(MAX_OBJECTS.to_le_bytes());
    items.resize(5 + MAX_OBJECTS as usize, b'N');
    let data = module(3495, 311, &items);
    assert_eq!(check(&data), None);
    let source = Memory(&data);
    let cancel = Cancel::default();
    cancel.cancel();
    let view = View::new(&source, 0, data.len() as u64, &cancel).unwrap();
    assert_eq!(
        boundary("pyc", &view).unwrap_err().kind(),
        io::ErrorKind::Other
    );
}

#[test]
#[ignore = "requires CPython 3.7 through 3.14"]
fn python_compiler() {
    let dir = tempfile::tempdir().unwrap();
    // Compile a fixed source fixture without importing or running the result.
    let status = std::process::Command::new("python3")
        .args([
            "-I",
            "-S",
            "-c",
            r#"
from pathlib import Path
import py_compile
source = Path('sample.py')
source.write_text("""
def outer(a, *, b=12345678901234567890):
    def child(value):
        try:
            return (value in {'apple', 'pear'}, a, b, 'café', 1.5, 2j)
        except TypeError:
            return None
    return child
""", encoding="utf-8")
for mode in py_compile.PycInvalidationMode:
    py_compile.compile(str(source), cfile=mode.name + '.pyc',
                       doraise=True, invalidation_mode=mode)
"#,
        ])
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(status.success());
    for name in ["TIMESTAMP", "UNCHECKED_HASH", "CHECKED_HASH"] {
        let bytes = std::fs::read(dir.path().join(format!("{name}.pyc"))).unwrap();
        exact(&bytes);
    }
}

fn legacy(key: &str, bytes: &[u8]) -> Option<u64> {
    let source = Memory(bytes);
    let cancel = Cancel::default();
    let v = View::new(&source, 0, bytes.len() as u64, &cancel).unwrap();
    boundary(key, &v).unwrap()
}

#[test]
fn palm_terminal_string_only() {
    let mut d = vec![0; 78];
    d[33] = 1;
    d[60..64].copy_from_slice(b"appl");
    d[77] = 2;
    d.extend(b"code\0\x01");
    d.extend(100u32.to_be_bytes());
    d.extend(b"tAIN\0\x01");
    d.extend(104u32.to_be_bytes());
    d.extend(b"\0\0xxxxExample\0tail");
    assert_eq!(legacy("prc", &d), Some(112));
    assert_eq!(legacy("prc", &d[..111]), None);
    d[88] = b'x';
    assert_eq!(legacy("prc", &d), None);
}

#[test]
fn windows_segment_fixups_and_resource() {
    let mut d = vec![0; 300];
    d[..2].copy_from_slice(b"MZ");
    d[60] = 64;
    let ne = &mut d[64..];
    ne[..2].copy_from_slice(b"NE");
    ne[4] = 112;
    ne[6] = 4;
    ne[28] = 1;
    ne[34] = 64;
    ne[36] = 72;
    ne[38] = 96;
    ne[40] = 100;
    ne[42] = 102;
    ne[50] = 4;
    ne[54] = 2;
    ne[64] = 12; // 192..208
    ne[66] = 16;
    ne[69] = 1; // Relocation records
    ne[72] = 3; // Resource shift
    ne[74] = 2;
    ne[76] = 1;
    ne[82] = 32; // 256..280
    ne[84] = 3;
    d[208] = 2;
    assert_eq!(legacy("exe", &d), Some(280));
    assert_eq!(legacy("exe", &d[..279]), None);
    d[64 + 36] = 96; // No resources. End at the segment fixups.
    assert_eq!(legacy("exe", &d), Some(226));
    d[64 + 50] = 255;
    assert_eq!(legacy("exe", &d), None);
}

// CPython 3.12, checked-hash cache for a module containing one function.
// The nested code shares strings, empty tuples and byte arrays via TYPE_REF.
#[test]
fn nested_compiler_output() {
    let hex = "cb0d0d0a03000000c587c024bde1c2e6e3000000000000000000000000020000000000\
               0000f30c00000097006403640184015a0079022904e903000000630200000000000000\
               000000000300000003000000f30c00000097007c007c0164016603530029024eda0568\
               656c6c6fa9002902da0161da016273020000002020fa0a6578616d706c652e7079da07\
               636f6d62696e65720900000001000000730d00000080009851a001a037984fd0152bf3\
               000000004e29017202000000290172090000007205000000720a0000007208000000da\
               083c6d6f64756c653e720b000000010000007308000000f003010101dc002b720a0000\
               00";
    let mut data: Vec<_> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    exact(&data);
    // Corrupt the final reference to the empty exception table.
    *data.last_mut().unwrap() = 1;
    assert_eq!(check(&data), None);
}
