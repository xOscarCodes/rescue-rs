//! Portable fixtures with nonaligned signatures and explicit trailing bytes.
use rescue::{Cancel, Event, Finding, Integrity, Options, run};
use std::io::Write;

fn scan(key: &str, data: &[u8], tail: &[u8], partial: bool) -> Vec<Finding> {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(&[0; 62]).unwrap();
    file.write_all(data).unwrap();
    file.write_all(tail).unwrap();
    let options = Options {
        formats: vec![key.into()],
        extended: key == "nes",
        threads: 2,
        chunk_size: if data.len() > 65536 { 65536 } else { 63 },
        partial,
        ..Options::default()
    };
    let mut hits = Vec::new();
    run(file.path(), None, &options, &Cancel::default(), |event| {
        if let Event::Found(hit) = event {
            hits.push(hit);
        }
    })
    .unwrap();
    hits
}

fn check(key: &str, ext: &str, data: &[u8]) {
    let hits = scan(key, data, &[0xdd; 256], false);
    assert_eq!(hits.len(), 1, "{hits:?}");
    let h = &hits[0];
    assert_eq!(
        (h.offset, h.size, h.extension.as_str(), h.integrity),
        (62, data.len() as u64, ext, Integrity::Structural)
    );
}

fn truncated(key: &str, data: &[u8]) {
    let cut = &data[..data.len() - 1];
    assert!(scan(key, cut, &[], false).is_empty());
    let hits = scan(key, cut, &[], true);
    assert!(
        hits.iter()
            .any(|f| f.offset == 62 && f.integrity == Integrity::Partial)
    );
}

fn frames(h: [u8; 4], base: usize, pads: &[u8]) -> Vec<u8> {
    let mut data = Vec::new();
    for &pad in pads {
        let mut frame = vec![0; base + usize::from(pad)];
        frame[..4].copy_from_slice(&h);
        frame[2] |= pad << 1;
        data.extend(frame);
    }
    data
}

#[test]
fn free_format_infers_spacing_across_padding_and_false_sync() {
    let header = [255, 251, 0, 0x44];
    let mut body = frames(header, 1306, &[1, 0, 1, 1, 0]);
    body[71..75].copy_from_slice(&header);
    check("mp3", "mp3", &body);
    let mut tagged = b"ID3\x04\0\0\0\0\0\x02xx".to_vec();
    tagged.extend(body);
    tagged.extend(b"TAG");
    tagged.extend([0; 125]);
    check("mp3", "mp3", &tagged);
    // MPEG-2 mono with CRC and MPEG-2.5 at 8 kHz.
    for (h, n) in [([255, 242, 4, 192], 300), ([255, 227, 8, 0], 5760)] {
        let data = frames(h, n, &[0, 1, 0]);
        check("mp3", "mp3", &data);
        truncated("mp3", &data);
    }
}

#[test]
fn free_format_rejects_short_inconsistent_or_impossible_runs() {
    let h = [255, 251, 0, 0];
    for (base, n) in [(417, 2), (15, 3), (2200, 3)] {
        assert!(scan("mp3", &frames(h, base, &vec![0; n]), &[], false).is_empty());
    }
    for (at, val) in [
        (417 + 2, 2),
        (834 + 2, 4),
        (834 + 2, 0x90),
        (834 + 3, 2),
        (834 + 3, 192),
    ] {
        let mut b = frames(h, 417, &[0; 3]);
        b[at] = val;
        assert!(scan("mp3", &b, &[], false).is_empty());
    }
}

fn ebml(id: &[u8], bytes: &[u8], open: bool) -> Vec<u8> {
    let mut out = id.to_vec();
    if open {
        out.extend([1, 255, 255, 255, 255, 255, 255, 255]);
    } else {
        assert!(bytes.len() < 127);
        out.push(128 + bytes.len() as u8);
    }
    out.extend(bytes);
    out
}

const CLUSTER: &[u8] = &[31, 67, 182, 117];
const TIME: &[u8] = &[0xe7, 0x81, 0];
// A SimpleBlock with a Cluster ID inside the frame payload.
const BLOCK: &[u8] = &[0xa3, 0x88, 0x81, 0, 0, 0x80, 31, 67, 182, 117];

fn movie(name: &[u8], tail: &[u8], open: bool) -> Vec<u8> {
    let mut out = ebml(&[26, 69, 223, 163], &ebml(&[66, 130], name, false), false);
    let mut seg = ebml(
        &[21, 73, 169, 102],
        &[0x2a, 0xd7, 0xb1, 0x83, 15, 66, 64],
        false,
    );
    seg.extend(ebml(
        &[22, 84, 174, 107],
        &[
            0xae, 0x8e, 0xd7, 0x81, 1, 0x83, 0x81, 1, 0x86, 0x86, b'V', b'_', b'V', b'P', b'0',
            b'9',
        ],
        false,
    ));
    seg.extend(tail);
    out.extend(ebml(&[24, 83, 128, 103], &seg, open));
    out
}

#[test]
fn streamed_matroska_closes_at_siblings_enclosing_end_and_next_document() {
    let mut tail = ebml(CLUSTER, &[TIME, BLOCK].concat(), true);
    // One-byte unknown size on the next Cluster, containing a BlockGroup.
    tail.extend(CLUSTER);
    tail.push(255);
    tail.extend(TIME);
    tail.extend([0xa0, 0x87, 0xa1, 0x85, 0x81, 0, 1, 0, 1]);
    let doc = movie(b"webm", &tail, true);
    check("mkv", "webm", &doc);
    let pair = scan("mkv", &doc, &doc, false);
    assert_eq!(pair.len(), 2);
    assert_eq!(pair[0].size, doc.len() as u64);
    assert_eq!(pair[1].size, doc.len() as u64);
    check("mkv", "mkv", &movie(b"matroska", &tail, false));
    tail.extend(ebml(&[0x1c, 0x53, 0xbb, 0x6b], &[0xbb, 0x80], false));
    for open in [false, true] {
        check("mkv", "mkv", &movie(b"matroska", &tail, open));
    }
    let sized = ebml(CLUSTER, &[TIME, BLOCK].concat(), false);
    check("mkv", "webm", &movie(b"webm", &sized, true));
}

#[test]
fn streamed_matroska_rejects_invalid_or_incomplete_children() {
    let mut invalid = BLOCK.to_vec();
    invalid[2] = 0x80;
    for body in [
        TIME.to_vec(),
        BLOCK.to_vec(),
        [TIME, &invalid].concat(),
        [TIME, &[0xa3, 0xff]].concat(),
        [TIME, BLOCK, TIME].concat(),
        [TIME, &[0xa0, 0x83, 0xa1, 0x81, 1]].concat(),
    ] {
        let doc = movie(b"webm", &ebml(CLUSTER, &body, true), true);
        assert!(scan("mkv", &doc, &[], false).is_empty());
    }
    let mut tail = ebml(CLUSTER, &[TIME, BLOCK].concat(), true);
    truncated("mkv", &movie(b"webm", &tail, true));
    tail.pop();
    // A child past an explicit Segment end is contradictory, even with extra bytes.
    assert!(scan("mkv", &movie(b"webm", &tail, false), &[0; 32], true).is_empty());
}

fn rom(prg: u8, chr: u8, upper: u8, len: usize) -> Vec<u8> {
    let mut data = vec![0; len];
    data[..10].copy_from_slice(&[78, 69, 83, 26, prg, chr, 4, 8, 0, upper]);
    data
}

#[test]
fn nes2_trainer_12_bit_counts_separate_exponents_and_legacy() {
    let image = rom(0, 1, 0x11, 528 + 256 * 16384 + 257 * 8192);
    check("nes", "nes", &image);
    for (prg, chr, high, len) in [
        (14 * 4 + 1, 1, 15, 3 * 16384 + 8192),
        (1, 12 * 4 + 2, 240, 16384 + 5 * 4096),
        (14 * 4, 13 * 4, 255, 16384 + 8192),
        (1, 0, 0, 16384),
    ] {
        let data = rom(prg, chr, high, 528 + len);
        check("nes", "nes", &data);
        truncated("nes", &data);
    }
    let mut legacy = rom(1, 1, 255, 16 + 16384 + 8192);
    legacy[6..8].fill(0);
    check("nes", "nes", &legacy);
}

#[test]
fn nes2_no_prg_unknown_tail_reserved_bits_or_overflow() {
    for (at, val) in [(4, 0), (12, 4), (13, 1), (14, 1), (15, 64)] {
        let mut image = rom(1, 1, 0, 528 + 16384 + 8192);
        image[at] = val;
        assert!(scan("nes", &image, &[], true).is_empty());
    }
    for (prg, chr) in [(255, 0), (252, 252), (252, 0)] {
        assert!(scan("nes", &rom(prg, chr, 255, 8192), &[], true).is_empty());
    }
}

#[test]
fn streamed_cluster_checks_fixed_lacing_and_size_vints() {
    // Two frames of two bytes, fixed lacing (flags bits 2..1 are 10).
    let mut block = [0xa3, 0x89, 0x81, 0, 0, 0x84, 1, 1, 2, 3, 4];
    let doc = |block: &[u8]| movie(b"webm", &ebml(CLUSTER, &[TIME, block].concat(), true), true);
    check("mkv", "webm", &doc(&block));
    block[6] = 2;
    assert!(scan("mkv", &doc(&block), &[], false).is_empty());
    block[6] = 1;
    for bad in [0, 0xff] {
        block[1] = bad;
        assert!(scan("mkv", &doc(&block), &[], true).is_empty());
    }
    // A known sibling does not become trailing media when its size is cut.
    let mut tail = doc(BLOCK);
    tail.extend([0x1c, 0x53, 0xbb, 0x6b, 1, 0]);
    assert!(scan("mkv", &tail, &[], false).is_empty());
}

#[test]
fn indexed_and_free_mp3_are_separate_runs() {
    let free = frames([255, 251, 0, 0], 500, &[0; 4]);
    let indexed = frames([255, 251, 0x90, 0], 417, &[0; 3]);
    for (first, second) in [(&free, &indexed), (&indexed, &free)] {
        let hits = scan("mp3", first, second, false);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].size, first.len() as u64);
        assert_eq!(hits[1].size, second.len() as u64);
    }
}
