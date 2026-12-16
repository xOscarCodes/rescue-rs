//! MS-OLEPS SummaryInformation property set, as used by file_doc.c.
use super::*;
use std::collections::HashSet;

const SUMMARY: &[u8; 16] = b"\xe0\x85\x9f\xf2\xf9\x4f\x68\x10\xab\x91\x08\x00\x2b\x27\xb3\xd9";

pub(super) fn read(stream: &[u8], out: &mut Metadata) -> Option<()> {
    if !stream.starts_with(&[0xfe, 0xff])
        || le16(stream, 2)? > 1
        || le32(stream, 24)? != 1
        || stream.get(28..44)? != SUMMARY
    {
        return None;
    }
    let at = le32(stream, 44)? as usize;
    if at < 48 || !at.is_multiple_of(4) {
        return None;
    }
    let set = stream.get(at..)?.get(..le32(stream, at)? as usize)?;
    let count = le32(set, 4)? as usize;
    if !(1..=1024).contains(&count) {
        return None;
    }
    let start = 8 + 8 * count;
    let mut fields = Vec::with_capacity(count);
    let mut seen = HashSet::new();
    for item in set.get(8..start)?.as_chunks::<8>().0 {
        let id = le32(item, 0)?;
        let p = le32(item, 4)? as usize;
        if !seen.insert(id) || !(start..set.len()).contains(&p) || !p.is_multiple_of(4) {
            return None;
        }
        fields.push((p, id));
    }
    // Table order needn't match value order. Bound each property at the
    // next offset, even for properties we don't interpret.
    fields.sort_unstable();
    let mut page = None;
    let mut name = None;
    let mut date = None;
    let mut end = set.len();
    for (offset, id) in fields.into_iter().rev() {
        let property = set.get(offset..end)?;
        let kind = le32(property, 0)?;
        match (id, kind) {
            (1, 2) => page = Some(le16(property, 4)?),
            (2, 30 | 31) => name = Some((kind, property)),
            (13, 64) => date = le64(property, 4),
            _ => (),
        }
        end = offset;
    }

    if let Some((kind, property)) = name
        && let Some(title) = title(property, kind, page)
    {
        out.name("OLE SummaryInformation Title", &title);
    }
    if let Some(ticks) = date
        && let Some((label, time)) = clocks::filetime("OLE SummaryInformation LastSaveTime", ticks)
    {
        out.time(label, time);
    }
    Some(())
}

fn title(property: &[u8], kind: u32, page: Option<u16>) -> Option<String> {
    let count = le32(property, 4)? as usize;
    if !(2..=4096).contains(&count) {
        return None;
    }
    let bytes = property
        .get(8..)?
        .get(..if kind == 31 { 2 * count } else { count })?;
    let text = if kind == 31 || page == Some(1200) {
        let words = bytes.strip_suffix(&[0, 0])?;
        if !words.len().is_multiple_of(2) || words.as_chunks::<2>().0.contains(&[0, 0]) {
            return None;
        }
        names::utf16(words)?
    } else {
        let bytes = bytes.strip_suffix(&[0])?;
        match page {
            Some(65001) => std::str::from_utf8(bytes).ok()?.into(),
            // With an ANSI code page only ASCII contributes to the
            // sanitized name. Keep non-ASCII bytes as word separators.
            Some(1250..=1258) => bytes
                .iter()
                .map(|&c| if c.is_ascii() { c as char } else { ' ' })
                .collect(),
            _ if bytes.is_ascii() => std::str::from_utf8(bytes).ok()?.into(),
            _ => return None,
        }
    };
    (!text.chars().any(char::is_control)).then_some(text)
}
