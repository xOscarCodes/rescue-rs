// Standalone detector. TGA has no reliable leading magic for the scan catalogue.
use rescue::{Cancel, View};
use std::io::{self, Write};

#[path = "../src/tga.rs"]
mod tga;

fn sample(kind: u8, width: u16, height: u16, depth: u8, descriptor: u8, image: &[u8]) -> Vec<u8> {
    let mut b = vec![0; 12];
    b[2] = kind;
    b.extend(width.to_le_bytes());
    b.extend(height.to_le_bytes());
    b.extend([depth, descriptor]);
    b.extend(image);
    b.extend([0; 8]);
    b.extend(b"TRUEVISION-XFILE.\0");
    b
}

fn detect(bytes: &[u8]) -> io::Result<Option<u64>> {
    let mut file = tempfile::tempfile()?;
    file.write_all(b"prefix")?;
    file.write_all(bytes)?;
    tga::size(&View::new(
        &file,
        6,
        bytes.len() as u64,
        &Cancel::default(),
    )?)
}

#[test]
fn truecolor_and_grayscale_with_exact_footers() -> io::Result<()> {
    for mut b in [
        sample(2, 5, 3, 24, 0x20, &[0; 45]),
        sample(2, 2, 1, 32, 8, &[0; 8]),
        sample(3, 2, 1, 8, 0, &[120; 2]),
        sample(10, 2, 1, 24, 0x20, &[0x81, 1, 2, 3]),
        sample(11, 4, 1, 8, 0, &[0x81, 3, 1, 7, 8]),
    ] {
        let expected = b.len() as u64;
        b.extend(b"trailing bytes");
        assert_eq!(detect(&b)?, Some(expected));
    }
    Ok(())
}

#[test]
fn rle_multiple_rows_and_packet_limits() -> io::Result<()> {
    let row = [0xff, 1, 2, 3, 0x8f, 1, 2, 3];
    let b = sample(10, 144, 1200, 24, 0x20, &row.repeat(1200));
    assert_eq!(detect(&b)?, Some(b.len() as u64));
    // One run cannot cover two rows, even when the overall count matches.
    assert!(detect(&sample(11, 2, 2, 8, 0, &[0x83, 2]))?.is_none());
    assert!(detect(&sample(11, 2, 2, 8, 0, &[0x81, 2]))?.is_none());
    assert!(detect(&sample(10, 1, 1, 24, 0, &[0x80, 1, 2]))?.is_none());
    Ok(())
}

#[test]
fn reject_inconsistent_headers_truncation_and_unrelated_footers() -> io::Result<()> {
    let original = sample(2, 2, 1, 24, 0, &[0; 6]);
    for i in 0..original.len() {
        assert!(detect(&original[..i])?.is_none());
    }
    for (index, byte) in [
        (1, 1),
        (2, 1),
        (3, 1),
        (12, 0),
        (14, 0),
        (16, 8),
        (17, 8),
        (17, 0x40),
        (24, 1),
        (28, 1),
        (32, 0),
        (49, 1),
    ] {
        let mut b = original.clone();
        b[index] = byte;
        assert!(detect(&b)?.is_none(), "byte {index} = {byte}");
    }
    let mut misplaced = original;
    misplaced.insert(24, 0);
    assert!(detect(&misplaced)?.is_none());
    let large = sample(2, 65535, 65535, 32, 8, &[]);
    assert!(detect(&large)?.is_none());
    Ok(())
}

#[test]
fn id_origin_literal_pixels_and_truncated_rle() -> io::Result<()> {
    // Two literal BGRA pixels followed by three identical ones.
    let pixels = [1, 4, 3, 2, 1, 8, 7, 6, 5, 0x82, 4, 3, 2, 1];
    let mut b = sample(10, 5, 1, 32, 0x38, &pixels);
    b[0] = 5;
    b[8..12].copy_from_slice(&[7, 0, 9, 0]);
    b.splice(18..18, *b"hello");
    assert_eq!(detect(&b)?, Some(b.len() as u64));
    for i in 0..b.len() {
        assert!(detect(&b[..i])?.is_none());
    }
    b[0] = 255;
    assert!(detect(&b)?.is_none());
    Ok(())
}
