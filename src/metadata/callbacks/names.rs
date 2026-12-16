use super::*;

pub(super) fn read(b: &[u8], size: u64, out: &mut Metadata) -> Option<()> {
    if let Some((label, name)) = embedded(b, size) {
        let text = std::str::from_utf8(name).ok()?;
        if !text.chars().any(char::is_control) {
            out.name(label, text);
        }
    } else if let Some((label, name)) = reference(b, size) {
        out.name(label, &name);
    } else if b.starts_with(b"<\0?\0x\0m\0l\0") {
        let data = utf16(b)?;
        data.strip_prefix(
            "<?xml version=\"1.0\" encoding=\"UTF-16\"?><!--GETRSFileHeaderSize=0x000008",
        )?;
        out.name("GETRS XML filename", &xml_title(&data, false)?);
    } else if b.starts_with(b"<?xml ") {
        out.name(
            "OpenDocument title",
            &xml_title(std::str::from_utf8(fixed(b)).ok()?, true)?,
        );
    } else if b.get(1..8)? == b"\0\0\0SCCA"
        && matches!(b[0], 17 | 23 | 26 | 30 | 31)
        && (84..=size).contains(&u64::from(le32(b, 12)?))
    {
        out.name("Prefetch executable", &utf16(b.get(16..76)?)?);
    }
    Some(())
}

pub(super) fn utf16(b: &[u8]) -> Option<String> {
    char::decode_utf16(
        b.as_chunks::<2>()
            .0
            .iter()
            .map(|x| u16::from_le_bytes([x[0], x[1]]))
            .take_while(|&x| x != 0),
    )
    .collect::<Result<String, _>>()
    .ok()
}

fn fixed(b: &[u8]) -> &[u8] {
    b.split(|&x| x == 0).next().unwrap_or_default()
}

fn terminated(b: &[u8]) -> Option<&[u8]> {
    b.get(..b.iter().position(|&x| x == 0)?)
}

type Field<'a> = (&'static str, &'a [u8]);

fn embedded(b: &[u8], size: u64) -> Option<Field<'_>> {
    if b.starts_with(b"\x55\xaa\x55\xaa\x60\0\0\0") && (36..=size).contains(&u64::from(le32(b, 8)?))
    {
        Some(("D2S character", terminated(b.get(20..36)?)?))
    } else if b.starts_with(b"\x01\x01\0\0\x28\0\0\0") && b.get(16..20)? == b"TBOS" {
        Some(("EXS instrument", fixed(b.get(20..84)?)))
    } else if b.starts_with(b"\xed\xab\xee\xdb\x03")
        && size >= 128
        && matches!(b[6..8], [0, 0 | 1])
        && matches!(b[78..80], [0, 0 | 1 | 5])
    {
        Some(("RPM lead name", fixed(&b[10..76])))
    } else if b.starts_with(b"PAR2\0PKT") {
        Some(("PAR2 FileDesc filename", par2(b)?))
    } else if matches!(b.get(..8)?, [0x45, 0x86, 0, 0, 6, 0, 1 | 2, 0]) {
        Some(("QuickBooks backup title", qbb(b)?))
    } else if b.get(1..12)? == b"\0\0\0relogic\x02" {
        let start = le32(b, 26)? as usize;
        if start < 30 {
            return None;
        }
        let (&len, field) = b.get(start..)?.split_first()?;
        if len >= 128 {
            return None;
        }
        Some(("Terraria world", field.get(..usize::from(len))?))
    } else if b.get(4..8)? == b"RED1" && b.get(10..12)? == b"R1" {
        let len = u64::from(be32(b, 0)?);
        if len > size {
            return None;
        }
        let field = b.get(67..len.min(512) as usize)?;
        let title = &field[..field.iter().position(|&c| c == 0 || c == b'.')?];
        if !title
            .iter()
            .all(|x| x.is_ascii_alphanumeric() || *x == b'_')
        {
            return None;
        }
        Some(("R3D clip", title))
    } else if size >= 384
        && b.get(192..198)? == b"\x24\xff\xae\x51\x69\x9a"
        && &b[12..16] != b"NTRJ"
    {
        Some(("NDS title", fixed(&b[..12])))
    } else if size >= 2510 && b.get(2500..2510)? == b"\0\0\x018.0\0\x02\x05\x03" {
        Some(("PZH name", terminated(&b[2510..b.len().min(3022)])?))
    } else if matches!(
        b.get(2..7)?,
        [b'-', b'l', b'h', b'0'..=b'7' | b'd', b'-'] | [b'-', b'l', b'z', b's' | b'4', b'-']
    ) && b.get(20)? == &0
    {
        let end = 22 + usize::from(*b.get(21)?);
        if usize::from(b[0]) != end
            || b.get(2..end + 2)?.iter().copied().fold(0, u8::wrapping_add) != b[1]
        {
            return None;
        }
        Some((
            "LZH first filename",
            b[22..end].split(|&x| x == 0 || x == b'.').next()?,
        ))
    } else if size >= 512 && matches!(&b[4..8], b"ftyp" | b"moov" | b"wide" | b"pnot" | b"mdat") {
        let n = u64::from(be32(b, 0)?);
        if !(8..=size).contains(&n) {
            return None;
        }
        match &b[4..8] {
            b"pnot" if n == 20 => (),
            b"wide" if n == 8 => (),
            b"moov" if (16..=1 << 24).contains(&n) => (),
            b"ftyp" if (20..=256).contains(&n) && n.is_multiple_of(4) && &b[8..12] == b"qt  " => (),
            b"mdat" if n > 8 => (),
            _ => return None,
        }
        Some(("QuickTime first atom", &b[4..8]))
    } else if b.starts_with(b"<") || b.starts_with(b"\n<") {
        markup(b)
    } else {
        None
    }
}

fn qbb(mut b: &[u8]) -> Option<&[u8]> {
    while b.starts_with(b"\x45\x86") {
        let (header, rest) = b.split_at_checked(8 + usize::from(le16(b, 4)?))?;
        if le16(header, 2)? == 2 {
            if le32(header, 14)? == 0 {
                return None;
            }
            return header.get(30..30 + usize::from(le16(header, 28)?));
        }
        b = rest;
    }
    None
}

fn par2(mut b: &[u8]) -> Option<&[u8]> {
    while b.starts_with(b"PAR2\0PKT") {
        let length = usize::try_from(le64(b, 8)?).ok()?;
        if length < 64 || !length.is_multiple_of(4) {
            return None;
        }
        let (packet, rest) = b.split_at_checked(length)?;
        if &packet[48..64] == b"PAR 2.0\0FileDesc" && length <= 4096 {
            let field = packet.get(120..)?;
            let name = fixed(field);
            if field.len() - name.len() > 3 || field[name.len()..].iter().any(|&c| c != 0) {
                return None;
            }
            return Some(name);
        }
        b = rest;
    }
    None
}

// Only direct text is accepted. Never load a DTD or resolve external entities.
fn xml_title(data: &str, office: bool) -> Option<String> {
    use quick_xml::{Reader, events::Event};
    let mut reader = Reader::from_str(data);
    reader.config_mut().check_comments = true;
    let mut depth = 0usize;
    let mut meta = false;
    loop {
        match reader.read_event().ok()? {
            Event::Start(e) => {
                let tag = e.name();
                if office && depth == 0 && tag.as_ref() != "office:document" {
                    return None;
                }
                if office && depth == 1 {
                    meta = tag.as_ref() == "office:meta";
                }
                if (office && depth == 2 && meta && tag.as_ref() == "dc:title")
                    || (!office && depth > 0 && tag.as_ref() == "filename")
                {
                    let text = reader.read_text(tag).ok()?;
                    let raw = text.xml10_content();
                    if raw.contains('<') {
                        return None;
                    }
                    return Some(quick_xml::escape::unescape(&raw).ok()?.into_owned());
                }
                depth += 1;
            }
            Event::End(_) if depth > 1 => depth -= 1,
            Event::End(_) | Event::DocType(_) | Event::Eof => return None,
            _ => (),
        }
    }
}

// Skip comments and stop at scripts or style sheets before the title.
fn markup(b: &[u8]) -> Option<Field<'_>> {
    let b = fixed(b).trim_ascii_start();
    let lower = b.to_ascii_lowercase();
    if !(lower.starts_with(b"<!doctype html>")
        || lower.starts_with(b"<html>")
        || lower.starts_with(b"<html "))
    {
        return None;
    }
    let open = b"<title>";
    let close = b"</title>";
    let mut pos = 0;
    while let Some(at) = memchr::memchr(b'<', &lower[pos..]) {
        pos += at;
        let tag = &lower[pos..];
        if tag.starts_with(open) {
            let start = pos + open.len();
            let end = start + memchr::memchr(b'<', &lower[start..])?;
            return lower[end..]
                .starts_with(close)
                .then_some(("HTML title", &b[start..end]));
        }
        if tag.starts_with(b"<!--") {
            pos += 4 + memchr::memmem::find(&tag[4..], b"-->")? + 3;
        } else {
            if [
                b"<body".as_slice(),
                b"</head",
                b"<script",
                b"<style",
                b"<![cdata[",
            ]
            .iter()
            .any(|s| tag.starts_with(s))
            {
                return None;
            }
            pos += memchr::memchr(b'>', tag)? + 1;
        }
    }
    None
}

fn reference(b: &[u8], size: u64) -> Option<(&'static str, String)> {
    if fat_dir(b) {
        let cluster = u32::from(le16(b, 20)?) << 16 | u32::from(le16(b, 26)?);
        if (2..0x0fff_fff0).contains(&cluster) {
            return Some(("FAT directory cluster", format!("cluster_{cluster}")));
        }
    } else if b.starts_with(b"FILE") {
        let usa = le16(b, 4)?;
        let count = le16(b, 6)?;
        let attr = le16(b, 20)?;
        let used = le32(b, 24)?;
        let allocated = le32(b, 28)?;
        if usa >= 48
            && count >= 2
            && usa.checked_add(count.checked_mul(2)?)? <= attr
            && attr.is_multiple_of(8)
            && u32::from(attr) < used
            && used <= allocated
            && allocated >= 512
            && allocated.is_power_of_two()
            && u64::from(allocated) <= size
        {
            return Some(("NTFS MFT record", format!("record_{}", le32(b, 44)?)));
        }
    } else if size >= 512
        && b.get(4..12)? == b"\x0c\0\x01\x02.\0\0\0"
        && b.get(18..24)? == b"\x02\x02..\0\0"
        && le32(b, 0)? != 0
        && le32(b, 12)? != 0
        && le16(b, 16)? >= 12
    {
        return Some(("ext directory inode", format!("inode_{}", le32(b, 0)?)));
    } else if size >= 1024
        && b.get(56..58)? == b"\x53\xef"
        && le32(b, 24)? <= 6
        && le32(b, 20)? <= 1
        && le32(b, 32)? > 0
        && le32(b, 40)? > 0
        && le32(b, 0)? > 0
    {
        let block = u64::from(le32(b, 20)?) + u64::from(le16(b, 90)?) * u64::from(le32(b, 32)?);
        if block < u64::from(le32(b, 4)?) {
            return Some(("ext superblock block", format!("sb_{block}")));
        }
    }
    for (stride, offset) in [(188, 0), (192, 4)] {
        if b.len() >= stride * 4
            && b.chunks_exact(stride)
                .take(8)
                .all(|pkt| pkt[offset] == 0x47 && pkt[offset + 3] & 0x30 != 0)
        {
            let pid = u16::from_be_bytes([b[offset + 1], b[offset + 2]]) & 0x1fff;
            return Some(("MPEG-TS first PID", format!("pid_{pid}")));
        }
    }
    None
}
