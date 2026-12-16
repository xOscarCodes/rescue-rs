//! Portable, synthetic ReiserFS 3.x trees. No mounted filesystem or native
//! tools required. Offsets are intentionally unaligned within a larger image.
use rescue::{
    Cancel,
    filesystem::{self, Filesystem},
    reiser,
};
use sha2::{Digest, Sha256};
use std::{fs, io};

const BASE: usize = 333;
const BS: usize = 1024;
const BLOCKS: usize = 125;
const ROOT: u64 = (1 << 32) | 2;
const DIR: u64 = (2 << 32) | 3;
const EMPTY: u64 = (2 << 32) | 4;
const FILE: u64 = (3 << 32) | 5;
const LINK: u64 = (3 << 32) | 6;
const SB: usize = BASE + 65536;
const MAP: usize = SB + BS;
const NODE: usize = BASE + 69 * BS;
const LEFT: usize = NODE + BS;
const RIGHT: usize = LEFT + BS;

fn u16_at(b: &mut [u8], i: usize, x: usize) {
    b[i..i + 2].copy_from_slice(&(x as u16).to_le_bytes());
}
fn u32_at(b: &mut [u8], i: usize, x: u32) {
    b[i..i + 4].copy_from_slice(&x.to_le_bytes());
}
fn id_at(b: &mut [u8], i: usize, id: u64) {
    u32_at(b, i, (id >> 32) as u32);
    u32_at(b, i + 4, id as u32);
}
fn stat(new: bool, mode: usize, size: usize) -> Vec<u8> {
    let mut b = vec![0; if new { 44 } else { 32 }];
    u16_at(&mut b, 0, mode);
    u16_at(&mut b, if new { 4 } else { 2 }, 2);
    u32_at(&mut b, 8, size as u32);
    b
}
fn directory(entries: &[(u64, &str)]) -> Vec<u8> {
    let mut body = vec![0; entries.len() * 16];
    for (i, &(target, name)) in entries.iter().enumerate().rev() {
        let start = body.len();
        u32_at(&mut body, i * 16, i as u32 + 1);
        id_at(&mut body, i * 16 + 4, target);
        u16_at(&mut body, i * 16 + 12, start);
        u16_at(&mut body, i * 16 + 14, if name == "hidden" { 0 } else { 4 });
        body.extend_from_slice(name.as_bytes());
        body.resize(start + name.len().next_multiple_of(8), 0);
    }
    body
}

struct Leaf {
    b: [u8; BS],
    end: usize,
    n: usize,
}
impl Leaf {
    fn new() -> Self {
        Self {
            b: [0; BS],
            end: BS,
            n: 0,
        }
    }
    fn item(&mut self, id: u64, key: u64, new: bool, count: usize, body: &[u8]) {
        let h = 24 + self.n * 24;
        self.end -= body.len();
        self.n += 1;
        id_at(&mut self.b, h, id);
        self.b[h + 8..h + 16].copy_from_slice(&key.to_le_bytes());
        u16_at(&mut self.b, h + 16, count);
        u16_at(&mut self.b, h + 18, body.len());
        u16_at(&mut self.b, h + 20, self.end);
        u16_at(&mut self.b, h + 22, usize::from(new));
        self.b[self.end..self.end + body.len()].copy_from_slice(body);
    }
    fn finish(mut self, dst: &mut [u8]) -> usize {
        let used = self.n * 24 + BS - self.end;
        u16_at(&mut self.b, 0, 1);
        u16_at(&mut self.b, 2, self.n);
        u16_at(&mut self.b, 4, BS - 24 - used);
        dst[..BS].copy_from_slice(&self.b);
        used
    }
}

fn item_body(b: &[u8], leaf: usize, item: usize) -> usize {
    let at = leaf + 24 + item * 24 + 20;
    leaf + usize::from(u16::from_le_bytes([b[at], b[at + 1]]))
}

fn fixture() -> Vec<u8> {
    let mut b = vec![0; BASE + BLOCKS * BS + 27];
    u32_at(&mut b, SB, BLOCKS as u32);
    u32_at(&mut b, SB + 4, (BLOCKS - 74) as u32);
    u32_at(&mut b, SB + 8, 69);
    u32_at(&mut b, SB + 12, 66);
    u32_at(&mut b, SB + 20, 2);
    u16_at(&mut b, SB + 44, BS);
    u16_at(&mut b, SB + 50, 1);
    b[SB + 52..SB + 61].copy_from_slice(b"ReIsEr2Fs");
    u16_at(&mut b, SB + 68, 3);
    u16_at(&mut b, SB + 70, 1);
    b[MAP..MAP + 9].fill(0xff); // 0..=71 allocated
    b[MAP + 9] = 8; // block 75
    b[MAP + 10] = 4; // block 82
    b[BASE + 82 * BS..BASE + 83 * BS].fill(0xab);
    b[BASE + 75 * BS..BASE + 76 * BS].fill(0xcd);
    let mut left = Leaf::new();
    let root = directory(&[
        (ROOT, "."),
        (1, ".."),
        (DIR, "sub"),
        (FILE, "alias"),
        (EMPTY, "empty"),
        (0, "hidden"),
    ]);
    left.item(ROOT, 0, true, 0, &stat(true, 0x41ed, root.len()));
    left.item(ROOT, (500 << 32) | 1, false, 6, &root);
    let sub = directory(&[(DIR, "."), (ROOT, ".."), (FILE, "x/\n\\y"), (LINK, "link")]);
    left.item(DIR, 0, false, 0, &stat(false, 0x41ed, sub.len()));
    left.item(DIR, (500 << 32) | 1, false, 4, &sub);
    left.item(EMPTY, 0, false, 0, &stat(false, 0x81a4, 0));
    left.item(FILE, 0, true, 0, &stat(true, 0x81a4, 3 * BS + 5));
    left.item(
        FILE,
        (1 << 60) | 1,
        true,
        0,
        &[82, 0, 0, 0, 0, 0, 0, 0, 75, 0, 0, 0],
    );
    let left_size = left.finish(&mut b[LEFT..]);
    let mut right = Leaf::new();
    right.item(
        FILE,
        (2 << 60) | (3 * BS + 1) as u64,
        true,
        0xffff,
        b"tail!pad",
    );
    right.item(LINK, 0, false, 0, &stat(false, 0xa1ff, 6));
    right.item(LINK, (0xffffffff << 32) | 1, false, 0xffff, b"/alias");
    let right_size = right.finish(&mut b[RIGHT..]);
    u16_at(&mut b, NODE, 2);
    u16_at(&mut b, NODE + 2, 1);
    u16_at(&mut b, NODE + 4, BS - 56);
    b.copy_within(RIGHT + 24..RIGHT + 40, NODE + 24);
    u32_at(&mut b, NODE + 40, 70);
    u16_at(&mut b, NODE + 44, left_size);
    u32_at(&mut b, NODE + 48, 71);
    u16_at(&mut b, NODE + 52, right_size);
    b
}

#[test]
fn hard_links_and_packed_tail_after_a_hole() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let image = d.path().join("disk");
    let dest = d.path().join("output");
    let b = fixture();
    fs::write(&image, &b)?;
    let c = Cancel::default();
    let off = BASE as u64;
    assert_eq!(filesystem::detect(&image, off, &c)?, Filesystem::Reiserfs);
    let mut entries = vec![];
    filesystem::list(&image, off, &c, |e| entries.push(e))?;
    assert_eq!(entries.len(), 5);
    assert!(
        entries
            .iter()
            .all(|e| !e.deleted && e.filesystem == Filesystem::Reiserfs)
    );
    assert!(
        entries
            .iter()
            .any(|e| e.path == "/sub" && e.directory && !e.recoverable)
    );
    assert!(
        entries
            .iter()
            .any(|e| e.path == "/sub/link" && !e.directory && !e.recoverable)
    );
    let names: Vec<_> = entries
        .iter()
        .filter(|e| e.id == FILE && e.recoverable && e.size == (3 * BS + 5) as u64)
        .map(|e| e.path.as_str())
        .collect();
    assert_eq!(names, ["/alias", "/sub/x���y"]);
    for id in [DIR, LINK, ROOT, 5, u64::MAX] {
        assert!(filesystem::recover(&image, off, id, &dest, &c).is_err());
        assert!(!dest.exists());
    }
    let mut expected = vec![0xab; BS];
    expected.extend([0; BS]);
    expected.extend([0xcd; BS]);
    expected.extend(b"tail!");
    let digest = filesystem::recover(&image, off, FILE, &dest, &c)?;
    assert_eq!(digest, format!("{:x}", Sha256::digest(&expected)));
    assert!(reiser::recover(&image, off, EMPTY, &dest, &c).is_err());
    assert_eq!(fs::read(&dest)?, expected);
    let empty = d.path().join("empty");
    reiser::recover(&image, off, EMPTY, &empty, &c)?;
    assert_eq!(empty.metadata()?.len(), 0);
    assert_eq!(fs::read(image)?, b);
    Ok(())
}

#[test]
fn free_runs_clip_padding_cancel_and_propagate_callback_errors() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let img = d.path().join("disk");
    fs::write(&img, fixture())?;
    let c = Cancel::default();
    let mut runs = vec![];
    filesystem::free_ranges(&img, BASE as u64, &c, |off, len| {
        runs.push(((off - BASE as u64) / BS as u64, len / BS as u64));
        Ok(())
    })?;
    assert_eq!(runs, [(72, 3), (76, 6), (83, 42)]);
    let e = reiser::free_ranges(&img, BASE as u64, &c, |_, _| {
        Err(io::Error::other("visitor"))
    })
    .unwrap_err();
    assert_eq!(e.to_string(), "visitor");
    let mut calls = 0;
    assert!(
        reiser::free_ranges(&img, BASE as u64, &c, |_, _| {
            calls += 1;
            c.cancel();
            Ok(())
        })
        .is_err()
    );
    assert_eq!(calls, 1);
    assert!(reiser::list(&img, BASE as u64, &c, |_| panic!()).is_err());
    Ok(())
}

#[test]
fn damaged_tree_allocation_or_journal_cannot_publish_or_emit_free_runs() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let img = d.path().join("disk");
    let dest = d.path().join("out");
    let c = Cancel::default();
    let off = BASE as u64;
    let input = fixture();
    let pointer = item_body(&input, LEFT, 6);
    let root_dir = item_body(&input, LEFT, 1);
    let cases: &[(usize, u32)] = &[
        (SB + 50, 0x65520002),
        (SB + 4, 52),
        (SB + 12, 100),
        (SB + 20, u32::MAX),
        (SB + 8, 68),
        (NODE + 40, 69),
        (NODE + 48, 70),
        (NODE + 24, 11),
        (NODE + 44, 0),
        (LEFT + 2, 65535),
        (RIGHT + 24 + 18, 0xffff),
        (RIGHT + 24 + 8, 2),
        (root_dir + 12, 0x40000),
        (root_dir + 16, 1),
        (pointer, 75),
        (pointer, 71),
        (pointer, 65),
        (pointer, 68),
        (pointer, 78),
        (pointer, u32::MAX),
        (MAP + 9, 0x4080),
        (MAP, 0xfffffffe),
    ];
    for &(at, value) in cases {
        let mut b = fixture();
        u32_at(&mut b, at, value);
        fs::write(&img, b)?;
        assert!(
            filesystem::recover(&img, off, FILE, &dest, &c).is_err(),
            "at {at}, {value}"
        );
        assert!(
            filesystem::free_ranges(&img, off, &c, |_, _| panic!("invalid free range at {at}"))
                .is_err()
        );
        assert!(!dest.exists());
    }
    assert_eq!(fs::read_dir(d.path())?.count(), 1);
    Ok(())
}

#[test]
fn spread_and_old_contiguous_bitmap_layouts() -> io::Result<()> {
    let d = tempfile::tempdir()?;
    let img = d.path().join("disk");
    for old in [false, true] {
        let mut b = fixture();
        let end = 8 * BS + 13;
        b.resize(BASE + BS * end, 0);
        u32_at(&mut b, SB, end as u32);
        u32_at(&mut b, SB + 4, (end - 75) as u32);
        u16_at(&mut b, SB + 70, 2);
        if old {
            b[SB + 52..SB + 61].copy_from_slice(b"ReIsErFs\0");
            u32_at(&mut b, SB + 12, 11);
            u32_at(&mut b, SB + 20, 57);
            b.copy_within(SB..MAP + BS, BASE + 8192);
            b[SB..MAP + BS].fill(0);
            b[BASE + 8192 + 2 * BS] = 1;
        } else {
            b[SB + 52..SB + 61].copy_from_slice(b"ReIsEr3Fs");
            u16_at(&mut b, SB + 74, 3);
            b[BASE + 8 * BS * BS] = 1;
        }
        fs::write(&img, b)?;
        let mut runs = vec![];
        filesystem::free_ranges(&img, BASE as u64, &Cancel::default(), |p, n| {
            runs.push((p, n));
            Ok(())
        })?;
        assert_eq!(runs.len(), 4);
        assert_eq!(
            runs[3],
            ((BASE + (8 * BS + 1) * BS) as u64, (12 * BS) as u64)
        );
    }
    Ok(())
}

#[test]
fn v1_indirect_with_short_last_block_and_unpadded_v1_direct_item() -> io::Result<()> {
    let mut b = fixture();
    // Replace the last object in the left leaf with old-format records.
    let mut left = Leaf::new();
    for i in 0..5 {
        let at = LEFT + 24 + 24 * i;
        let start = item_body(&b, LEFT, i);
        let end = if i == 0 {
            LEFT + BS
        } else {
            item_body(&b, LEFT, i - 1)
        };
        left.item(
            match i {
                0 | 1 => ROOT,
                2 | 3 => DIR,
                _ => EMPTY,
            },
            if i == 1 || i == 3 { (500 << 32) | 1 } else { 0 },
            i == 0,
            usize::from(b[at + 16]),
            &b[start..end],
        );
    }
    left.item(FILE, 0, false, 0, &stat(false, 0x81a4, 2 * BS + 7));
    left.item(
        FILE,
        (0xfffffffe << 32) | 1,
        false,
        BS - 7,
        &[82, 0, 0, 0, 0, 0, 0, 0, 75, 0, 0, 0],
    );
    let used = left.finish(&mut b[LEFT..]);
    u16_at(&mut b, NODE + 44, used);
    let mut right = Leaf::new();
    right.item(LINK, 0, false, 0, &stat(false, 0x81a4, 3));
    right.item(LINK, (0xffffffff << 32) | 1, false, 0xffff, b"old");
    let used = right.finish(&mut b[RIGHT..]);
    u16_at(&mut b, NODE + 52, used);
    b.copy_within(RIGHT + 24..RIGHT + 40, NODE + 24);
    let d = tempfile::tempdir()?;
    let image = d.path().join("disk");
    fs::write(&image, b)?;
    let output = d.path().join("indirect");
    reiser::recover(&image, BASE as u64, FILE, &output, &Cancel::default())?;
    let mut expected = vec![0xab; BS];
    expected.extend([0; BS]);
    expected.extend([0xcd; 7]);
    assert_eq!(fs::read(output)?, expected);
    let output = d.path().join("direct");
    reiser::recover(&image, BASE as u64, LINK, &output, &Cancel::default())?;
    assert_eq!(fs::read(output)?, b"old");
    Ok(())
}

#[test]
fn hidden_or_incomplete_objects_and_directory_loops_cannot_publish() -> io::Result<()> {
    let mut b = fixture();
    let root = item_body(&b, LEFT, 1);
    let stat = item_body(&b, LEFT, 5);
    u16_at(&mut b, root + 4 * 16 + 14, 0);
    u32_at(&mut b, stat + 8, (3 * BS + 12) as u32);
    let d = tempfile::tempdir()?;
    let image = d.path().join("disk");
    let out = d.path().join("out");
    fs::write(&image, &b)?;
    let mut ids = vec![];
    let c = Cancel::default();
    reiser::list(&image, BASE as u64, &c, |e| {
        ids.push(e.id);
        assert!(!e.recoverable);
    })?;
    assert!(ids.contains(&FILE) && !ids.contains(&EMPTY));
    for id in [FILE, EMPTY] {
        assert!(reiser::recover(&image, BASE as u64, id, &out, &c).is_err());
    }
    let mut b = fixture();
    id_at(&mut b, root + 2 * 16 + 4, ROOT);
    fs::write(&image, b)?;
    assert!(reiser::recover(&image, BASE as u64, FILE, &out, &c).is_err());
    assert!(!out.exists());
    Ok(())
}
