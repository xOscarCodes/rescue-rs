//! Contiguous single-volume ZIP and ZIP64 (PKWARE APPNOTE 4.3 and 4.5.3).
use super::*;

const MARKER: u64 = u32::MAX as u64;
const DESCRIPTOR: u16 = 8;

fn le64(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[..8].try_into().unwrap())
}

// Only fields with a saturated counterpart occur in the ZIP64 extra.
// Their order differs from the order in the fixed header.
struct Entry {
    expanded: u64,
    compressed: u64,
    offset: u64,
    disk: u32,
    wide_sizes: bool,
}

impl Entry {
    fn new(sizes: &[u8], offset: u32, disk: u16) -> Self {
        let compressed = le32(sizes) as u64;
        let expanded = le32(&sizes[4..]) as u64;
        Self {
            expanded,
            compressed,
            offset: offset.into(),
            disk: disk.into(),
            wide_sizes: expanded == MARKER || compressed == MARKER,
        }
    }

    fn local(h: &[u8; 30]) -> Self {
        Self::new(&h[18..], 0, 0)
    }

    fn resolve(mut self, v: &View<'_>, pos: u64, len: u16) -> io::Result<Option<Self>> {
        let needed = self.wide_sizes || self.offset == MARKER || self.disk == u16::MAX as u32;
        if len == 0 {
            return Ok((!needed && self.disk == 0).then_some(self));
        }
        // A whole extra area is at most 65535 bytes. Do not read beyond
        // it even if an inner length claims part of the next record.
        let mut data = vec![0; usize::from(len)];
        v.read_at(pos, &mut data)?;
        let mut fields = data.as_slice();
        let mut found = false;
        while !fields.is_empty() {
            // zipalign can end an otherwise valid extra area with padding.
            if fields.len() < 4 {
                require!(fields.iter().all(|&byte| byte == 0));
                break;
            }
            let id = le16(fields);
            let size = usize::from(le16(&fields[2..]));
            require!(size <= fields.len() - 4);
            let (mut field, rest) = fields[4..].split_at(size);
            fields = rest;
            if id != 1 {
                continue;
            }
            require!(!found && needed);
            found = true;
            for value in [&mut self.expanded, &mut self.compressed, &mut self.offset] {
                if *value == MARKER {
                    require!(field.len() >= 8);
                    *value = le64(field);
                    field = &field[8..];
                }
            }
            if self.disk == u16::MAX as u32 {
                require!(field.len() >= 4);
                self.disk = le32(field);
                field = &field[4..];
            }
            require!(field.is_empty());
        }
        require!(found == needed && self.disk == 0);
        Ok(Some(self))
    }
}

struct Directory {
    start: u64,
    end: u64,
    count: u64,
    origin: u64,
}

// The locator always sits immediately before the ordinary EOCD. Its
// archive-relative pointer is authoritative even with an extensible sector
// following the fixed ZIP64 record, or unsaturated classic fields.
fn zip64(
    v: &View<'_>,
    locator_pos: u64,
    locator: &[u8; 20],
    end: &[u8; 22],
    origin: u64,
) -> io::Result<Option<Directory>> {
    require!(le32(&locator[4..]) == 0 && le32(&locator[16..]) == 1);
    let Some(pos) = le64(&locator[8..]).checked_add(origin) else {
        return Ok(None);
    };
    require!(pos <= locator_pos && locator_pos - pos >= 56);
    let h = read::<56>(v, pos)?;
    require!(&h[..4] == b"PK\x06\x06" && le64(&h[4..]) == locator_pos - pos - 12);
    require!(le16(&h[14..]) >= 45 && h[16..24] == [0; 8]);
    let count = le64(&h[32..]);
    let len = le64(&h[40..]);
    let offset = le64(&h[48..]);
    require!(count == le64(&h[24..]));
    for (p, value) in [(4, 0), (6, 0), (8, count), (10, count)] {
        let legacy = le16(&end[p..]);
        require!(legacy == u16::MAX || u64::from(legacy) == value);
    }
    for (p, value) in [(12, len), (16, offset)] {
        let legacy = le32(&end[p..]);
        require!(legacy == u32::MAX || u64::from(legacy) == value);
    }
    require!(len <= pos && (pos - len).checked_sub(origin) == Some(offset));
    Ok(Some(Directory {
        start: pos - len,
        end: pos,
        count,
        origin,
    }))
}

pub(in crate::formats) fn probe(v: &View<'_>) -> Probe {
    // Some writers count the optional PK00 marker in every offset. Others
    // prepend it after writing. Use one consistent origin for all records.
    let prefix = if read::<4>(v, 0)? == *b"PK00" { 4 } else { 0 };
    let mut pos = prefix;
    // Skip known payloads, including huge sparse or encrypted members.
    // With a data descriptor we must obtain sizes from the directory.
    for _ in 0..MAX_RECORDS {
        if read::<4>(v, pos)? != *b"PK\x03\x04" {
            require!(pos > prefix);
            break;
        }
        let h = read::<30>(v, pos)?;
        let n = le16(&h[26..]);
        let extra = le16(&h[28..]);
        require!(n > 0 && le16(&h[4..]) <= 100);
        let Some(fields) = (pos + 30).checked_add(n.into()) else {
            return Ok(None);
        };
        let Some(data) = fields.checked_add(extra.into()) else {
            return Ok(None);
        };
        if le16(&h[6..]) & DESCRIPTOR != 0 {
            pos = data;
            break;
        }
        let Some(entry) = Entry::local(&h).resolve(v, fields, extra)? else {
            return Ok(None);
        };
        let Some(stop) = data.checked_add(entry.compressed) else {
            return Ok(None);
        };
        pos = stop;
    }

    let mut buf = [0; 16384];
    let mut seen = false;
    while pos < v.len() && v.len() - pos >= 4 {
        let chunk = &mut buf[..(v.len() - pos).min(16384) as usize];
        v.read_at(pos, chunk)?;
        for i in memchr::memmem::find_iter(chunk, b"PK\x05\x06") {
            seen = true;
            let eocd = pos + i as u64;
            let end = read::<22>(v, eocd)?;
            // All candidates follow at least the first 30-byte local header.
            let locator = read::<20>(v, eocd - 20)?;
            let stored = u64::from(le32(&end[16..]));
            let len = u64::from(le32(&end[12..]));
            let origin = if stored + len == eocd { 0 } else { prefix };
            let start = stored + origin;
            // A classic member comment can contain the locator signature.
            // Prefer the ordinary directory if it ends exactly here.
            let dir = if start + len != eocd && &locator[..4] == b"PK\x06\x07" {
                let mut dir = zip64(v, eocd - 20, &locator, &end, 0)?;
                if dir.is_none() && prefix > 0 {
                    dir = zip64(v, eocd - 20, &locator, &end, prefix)?;
                }
                let Some(dir) = dir else { continue };
                dir
            } else {
                // When probing a later local header of the enclosing ZIP,
                // stop once we reach the enclosing directory.
                if start + len > eocd
                    && len >= 46
                    && len <= eocd
                    && read::<4>(v, eocd - len)? == *b"PK\x01\x02"
                {
                    return Ok(None);
                }
                if start + len != eocd || len < 46 || start < 30 {
                    continue;
                }
                let count = le16(&end[10..]);
                require!(end[4..8] == [0; 4] && count == le16(&end[8..]));
                Directory {
                    start,
                    end: eocd,
                    count: count.into(),
                    origin,
                }
            };
            let Some(ext) = directory(v, dir, prefix)? else {
                return Ok(None);
            };
            let comment = u64::from(le16(&end[20..]));
            if comment > v.len() - (eocd + 22) {
                return truncated();
            }
            return complete(v, eocd + 22 + comment, ext, Integrity::Structural);
        }
        pos += chunk.len() as u64 - 3;
    }
    if seen {
        return Ok(None);
    }
    truncated()
}

// A descriptor signature is optional, and the CRC itself can equal that
// signature. Compare the full tuple in either encoding before consuming it.
fn descriptor_end(
    v: &View<'_>,
    stop: u64,
    limit: u64,
    crc: u32,
    entry: &Entry,
    wide: bool,
) -> io::Result<Option<u64>> {
    let mut expected = [0; 20];
    expected[..4].copy_from_slice(&crc.to_le_bytes());
    let len = if wide {
        expected[4..12].copy_from_slice(&entry.compressed.to_le_bytes());
        expected[12..].copy_from_slice(&entry.expanded.to_le_bytes());
        20
    } else {
        expected[4..8].copy_from_slice(&(entry.compressed as u32).to_le_bytes());
        expected[8..12].copy_from_slice(&(entry.expanded as u32).to_le_bytes());
        12
    };
    require!(limit - stop >= len as u64);
    let mut data = [0; 24];
    v.read_at(stop, &mut data[..len])?;
    if data[..len] == expected[..len] {
        return Ok(Some(stop + len as u64));
    }
    require!(&data[..4] == b"PK\x07\x08" && limit - stop >= len as u64 + 4);
    v.read_at(stop + len as u64, &mut data[len..len + 4])?;
    require!(data[4..len + 4] == expected[..len]);
    Ok(Some(stop + len as u64 + 4))
}

// Markers adapted from TestDisk's src/file_zip.c. The first member is
// identified by its physical offset, independent of central directory order.
// Keep just constant-size evidence and never reuse an archive-supplied name.
#[derive(Default)]
struct Package {
    types: bool,
    office: Option<&'static str>,
    first: Option<&'static str>,
    home_end: Option<u64>,
    zero: Option<u64>,
    named: Option<(u64, &'static str)>,
    android: bool,
    chrome: bool,
    java: bool,
}

impl Package {
    fn member(&mut self, name: &[u8], off: u64, end: u64, first: bool, checked: bool) {
        // Retain the existing OOXML name-pair rules, including for opaque
        // members. The content-types file on its own does not imply Word.
        match name {
            b"[Content_Types].xml" => self.types = true,
            b"word/document.xml" => self.office = Some("docx"),
            b"xl/workbook.xml" => self.office = Some("xlsx"),
            b"ppt/presentation.xml" => self.office = Some("pptx"),
            b"visio/document.xml" if checked && self.office.is_none() => self.office = Some("vsdx"),
            _ => {}
        }
        if !checked {
            return;
        }
        if first {
            match name {
                b"doc.kml" => self.first = Some("kmz"),
                b"Song.xml" => self.first = Some("xrns"),
                b"local.rdf" => self.first = Some("celtx"),
                b"Document.xml" => self.first = Some("FCStd"),
                b"project.json" => self.first = Some("sb3"),
                b"document.json" => self.first = Some("sketch"),
                b"Home" => self.home_end = Some(end),
                _ => {
                    if let Some(id) = name.strip_prefix(b"atlases/atlas_ID")
                        && !id.is_empty()
                        && !id.iter().any(|b| matches!(b, 0 | b'/' | b'\\'))
                    {
                        self.first = Some("bbdoc");
                    }
                }
            }
        }
        match name {
            b"AndroidManifest.xml" => self.android = true,
            b"0" => self.zero = Some(self.zero.map_or(off, |prev| prev.min(off))),
            _ if name.eq_ignore_ascii_case(b"chrome.manifest") => self.chrome = true,
            _ if name.eq_ignore_ascii_case(b"META-INF/MANIFEST.MF") => self.java = true,
            _ => {}
        }
        let ext = match name {
            b"QuickLook/Thumbnail.jpg" => "pages",
            b"imsmanifest.xml" => "notebook",
            b"Index/Document.iwa" => "numbers",
            b"mathcad/worksheet.xml" => "mctx",
            b"xsd/MindManagerApplication.xsd" => "mmap",
            _ => return,
        };
        if self.named.is_none_or(|(at, _)| off < at) {
            self.named = Some((off, ext));
        }
    }

    fn extension(self) -> &'static str {
        if self.types
            && let Some(ext) = self.office
        {
            return ext;
        }
        if let Some(ext) = self.first {
            return ext;
        }
        if self.home_end.is_some() && self.home_end == self.zero {
            return "sh3d";
        }
        // Signed Android and Mozilla packages can both have Java manifests.
        // META-INF by itself never establishes an APK.
        if self.android {
            "apk"
        } else if self.chrome {
            "xpi"
        } else if let Some((_, ext)) = self.named {
            ext
        } else if self.java {
            "jar"
        } else {
            "zip"
        }
    }
}

// ODF and EPUB specify an uncompressed initial mimetype member. Match
// complete values only. Unknown MIME types leave the extension undecided.
fn mimetype(value: &[u8]) -> Option<&'static str> {
    Some(match value {
        b"application/epub+zip" | b"application/epub+zip\r\n" => "epub",
        b"application/vnd.oasis.opendocument.text" => "odt",
        b"application/vnd.oasis.opendocument.graphics" => "odg",
        b"application/vnd.oasis.opendocument.spreadsheet" => "ods",
        b"application/vnd.oasis.opendocument.presentation" => "odp",
        b"application/vnd.sun.xml.writer" => "sxw",
        b"application/vnd.sun.xml.draw" => "sxd",
        b"application/vnd.sun.xml.calc" => "sxc",
        b"application/vnd.sun.xml.impress" => "sxi",
        b"application/vnd.adobe.indesign-idml-package" => "indd",
        b"application/vnd.adobe.sparkler.project+dcxucf" => "xd",
        b"image/openraster" => "ora",
        b"application/x-krita" => "kra",
        _ => return None,
    })
}

// Names are compared as raw bytes and never become filesystem paths.
// Encrypted or unsupported codecs receive structural checks only.
fn directory(v: &View<'_>, dir: Directory, prefix: u64) -> io::Result<Option<&'static str>> {
    let Directory {
        start,
        end,
        count,
        origin,
    } = dir;
    require!((1..=MAX_RECORDS as u64).contains(&count) && count <= (end - start) / 47);
    let mut pos = start;
    let mut package = Package::default();
    let mut remaining = MAX_EXPANDED;
    // Directories need not list members in order. Keep one interval per
    // validated member, never preallocating from an untrusted record count.
    let mut ranges = std::collections::BTreeMap::new();
    for _ in 0..count {
        require!(end - pos >= 46);
        let h = read::<46>(v, pos)?;
        require!(&h[..4] == b"PK\x01\x02");
        let flags = le16(&h[8..]);
        let method = le16(&h[10..]);
        let crc = le32(&h[16..]);
        let n = le16(&h[28..]) as u64;
        let extra = le16(&h[30..]);
        let len = 46 + n + u64::from(extra) + u64::from(le16(&h[32..]));
        require!(n > 0 && len <= end - pos);
        let fixed = Entry::new(&h[20..], le32(&h[42..]), le16(&h[34..]));
        let Some(entry) = fixed.resolve(v, pos + 46 + n, extra)? else {
            return Ok(None);
        };
        let Some(off) = origin.checked_add(entry.offset) else {
            return Ok(None);
        };
        require!(off >= prefix && off <= start && start - off >= 30);
        let local = read::<30>(v, off)?;
        require!(
            &local[..4] == b"PK\x03\x04" && local[6..10] == h[8..12] && local[26..28] == h[28..30]
        );
        let extra = le16(&local[28..]);
        let header = 30 + n + u64::from(extra);
        require!(header <= start - off);
        let data = off + header;
        let Entry {
            compressed,
            expanded,
            ..
        } = entry;
        require!(compressed <= start - data);
        let stop = data + compressed;
        let Some(sizes) = Entry::local(&local).resolve(v, off + 30 + n, extra)? else {
            return Ok(None);
        };
        let mut name = vec![0; n as usize];
        let mut original = vec![0; n as usize];
        v.read_at(pos + 46, &mut name)?;
        v.read_at(off + 30, &mut original)?;
        require!(name == original);
        let descriptor = flags & DESCRIPTOR != 0;
        let local_crc = le32(&local[14..]);
        require!(local_crc == crc || (descriptor && local_crc == 0));
        require!(sizes.compressed == compressed || (descriptor && sizes.compressed == 0));
        require!(sizes.expanded == expanded || (descriptor && sizes.expanded == 0));
        let local_end = if descriptor {
            // A writer may force ZIP64 in a local header and then write
            // ordinary directory sizes once it knows the actual length.
            let wide = sizes.wide_sizes || entry.wide_sizes;
            let Some(end) = descriptor_end(v, stop, start, crc, &entry, wide)? else {
                return Ok(None);
            };
            end
        } else {
            stop
        };
        // Existing ranges are disjoint. Of the ranges starting before
        // local_end, the last one also has the greatest end offset.
        if let Some((_, &previous_end)) = ranges.range(..local_end).next_back() {
            require!(previous_end <= off);
        }
        ranges.insert(off, local_end);
        let mut checked = false;
        if flags & 1 == 0 {
            match method {
                0 => {
                    require!(compressed == expanded);
                    let mut sum = crc32fast::Hasher::new();
                    if off == prefix && name == b"mimetype" && compressed <= 128 {
                        let mut buf = [0; 128];
                        let value = &mut buf[..compressed as usize];
                        v.read_at(data, value)?;
                        sum.update(value);
                        package.first = mimetype(value);
                    } else {
                        update_crc(v, data, compressed, &mut sum)?;
                    }
                    require!(sum.finalize() == crc);
                    checked = true;
                }
                8 if expanded <= remaining => {
                    let stream = match inflate(v, data, compressed, expanded) {
                        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
                        other => other?,
                    };
                    let Some(stream) = stream else {
                        return Ok(None);
                    };
                    require!(
                        stream.compressed == compressed
                            && stream.expanded == expanded
                            && stream.crc == crc
                    );
                    remaining -= expanded;
                    checked = true;
                }
                _ => {}
            }
        }
        package.member(&name, off, local_end, off == prefix, checked);
        pos += len;
    }
    require!(ranges.contains_key(&prefix) && pos == end);
    Ok(Some(package.extension()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cancel, ImageSource};

    struct Sparse {
        head: Vec<u8>,
        tail_pos: u64,
        tail: Vec<u8>,
    }

    impl ImageSource for Sparse {
        fn read_chunk(&self, offset: u64, dst: &mut [u8]) -> io::Result<usize> {
            let block = if offset < self.tail_pos {
                &self.head[offset as usize..]
            } else {
                &self.tail[(offset - self.tail_pos) as usize..]
            };
            // Reading the payload or wrapping an offset is a test failure.
            dst.copy_from_slice(&block[..dst.len()]);
            Ok(dst.len())
        }
    }

    #[test]
    fn zip64_member_and_offsets_above_four_gib() {
        // The encrypted first member is opaque. The second has a normal
        // empty payload and only its header offset needs the ZIP64 extra.
        let size = (1u64 << 32) + 123;
        let mut head = b"PK\x03\x04\x2d\0\x01\0".to_vec();
        head.extend([0; 10]);
        head.extend([255; 8]);
        head.extend(b"\x01\0\x14\0a\x01\0\x10\0");
        head.extend(size.to_le_bytes());
        head.extend((size + 12).to_le_bytes());
        let tail_pos = head.len() as u64 + size + 12;
        let mut tail = b"PK\x03\x04\x2d\0".to_vec();
        tail.extend([0; 20]);
        tail.extend(b"\x01\0\0\0b");
        let start = tail_pos + tail.len() as u64;
        tail.extend(b"PK\x01\x02\x2d\0");
        tail.extend(&head[4..30]);
        tail.extend([0; 14]);
        tail.extend(&head[30..]);
        tail.extend(b"PK\x01\x02\x2d\0");
        tail.extend_from_within(4..28);
        tail.extend(12u16.to_le_bytes());
        tail.extend([0; 10]);
        tail.extend([255; 4]);
        tail.extend(b"b\x01\0\x08\0");
        let offset_field = tail.len();
        tail.extend(tail_pos.to_le_bytes());
        let end = tail_pos + tail.len() as u64;
        tail.extend(b"PK\x06\x06");
        tail.extend(44u64.to_le_bytes());
        tail.extend(b"\x2d\0\x2d\0");
        tail.extend([0; 8]);
        tail.extend(2u64.to_le_bytes());
        tail.extend(2u64.to_le_bytes());
        tail.extend((end - start).to_le_bytes());
        tail.extend(start.to_le_bytes());
        tail.extend(b"PK\x06\x07\0\0\0\0");
        tail.extend(end.to_le_bytes());
        tail.extend(1u32.to_le_bytes());
        tail.extend(b"PK\x05\x06\0\0\0\0\x02\0\x02\0");
        tail.extend(((end - start) as u32).to_le_bytes());
        tail.extend(b"\xff\xff\xff\xff\0\0");

        let len = tail_pos + tail.len() as u64;
        let mut source = Sparse {
            head,
            tail_pos,
            tail,
        };
        let cancel = Cancel::default();
        let check = |s: &Sparse| probe(&View::new(s, 0, len, &cancel).unwrap()).unwrap();
        let extent = check(&source).unwrap();
        assert_eq!(extent.size, len);
        assert_eq!(extent.integrity, Integrity::Structural);
        source.tail[offset_field + 4] ^= 2;
        assert!(check(&source).is_none());
    }
}
