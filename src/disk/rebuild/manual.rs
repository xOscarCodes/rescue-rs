//! A complete, explicit table for unrecognised or damaged volumes. Keep
//! this separate from the scan-based builders, which require evidence.
use super::*;
use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor, value::MapAccessDeserializer},
};
use std::{fmt, marker::PhantomData};

const MAX_PLAN: u64 = 256 * 1024;

// Serde normally accepts a positional array for a named struct. Require
// field names so a pair of numbers cannot silently swap offset and size.
// Pass the original map through so duplicate fields are still rejected.
struct Entry<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Entry<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Object<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Object<T> {
            type Value = Entry<T>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a partition object with named fields")
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Entry)
            }
        }
        deserializer.deserialize_map(Object(PhantomData))
    }
}

#[derive(Deserialize)]
#[serde(tag = "scheme", rename_all = "lowercase", deny_unknown_fields)]
enum Plan {
    Mbr { partitions: Vec<Entry<DosEntry>> },
    Gpt { partitions: Vec<Entry<GuidEntry>> },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DosEntry {
    offset: u64,
    size: u64,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    active: bool,
    #[serde(default)]
    logical: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GuidEntry {
    offset: u64,
    size: u64,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    name: String,
}

fn dos_type(text: &str) -> io::Result<u8> {
    let digits = text.strip_prefix("0x").unwrap_or(text);
    if digits.len() != 2 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("MBR type must be two hexadecimal digits"));
    }
    let kind = u8::from_str_radix(digits, 16).map_err(|_| invalid("invalid MBR type"))?;
    check_mbr_type(kind)?;
    Ok(kind)
}

fn guid_type(text: &str) -> io::Result<[u8; 16]> {
    if text.len() != 36
        || text.bytes().enumerate().any(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b != b'-'
            } else {
                !b.is_ascii_hexdigit()
            }
        })
    {
        return Err(invalid("expected a GPT type GUID in 8-4-4-4-12 notation"));
    }
    let number = u128::from_str_radix(&text.replace('-', ""), 16)
        .map_err(|_| invalid("invalid GPT type GUID"))?;
    if number == 0 {
        return Err(invalid("zero GPT type GUID indicates an unused partition"));
    }
    let mut bytes = number.to_be_bytes();
    bytes[..4].reverse();
    bytes[4..6].reverse();
    bytes[6..8].reverse();
    Ok(bytes)
}

impl Plan {
    fn volumes(self, view: &View<'_>, ss: u64) -> io::Result<(Table, Vec<Volume>)> {
        let mut list = Vec::new();
        match self {
            Self::Mbr { mut partitions } => {
                let mut free = usable(view, ss, Table::Mbr, partitions.len())?;
                mbr_ops::reject_gpt(view)?;
                let mut sector = [0; 512];
                view.read_at(0, &mut sector)?;
                if sector[510..] == [0x55, 0xaa]
                    && sector[446..510]
                        .as_chunks::<16>()
                        .0
                        .iter()
                        .any(|entry| entry[4] == 0xee)
                {
                    return Err(invalid("cannot replace a protective MBR with a DOS table"));
                }
                partitions.sort_unstable_by_key(|Entry(p)| p.offset);
                for Entry(p) in partitions {
                    let (start, count) = place(&mut free, ss, Table::Mbr, p.offset, p.size)?;
                    list.push(Volume {
                        start,
                        count,
                        logical: p.logical,
                        active: p.active,
                        kind: dos_type(&p.kind)?,
                        filesystem: None,
                        gpt_type: [0; 16],
                        name: String::new(),
                    });
                }
                Ok((Table::Mbr, list))
            }
            Self::Gpt { mut partitions } => {
                let mut free = usable(view, ss, Table::Gpt, partitions.len())?;
                partitions.sort_unstable_by_key(|Entry(p)| p.offset);
                for Entry(p) in partitions {
                    let (start, count) = place(&mut free, ss, Table::Gpt, p.offset, p.size)?;
                    if p.name.encode_utf16().count() > 36
                        || p.name.contains(crate::filesystem::unsafe_label_char)
                    {
                        return Err(invalid("invalid GPT name or longer than 36 UTF-16 units"));
                    }
                    list.push(Volume {
                        start,
                        count,
                        logical: false,
                        active: false,
                        kind: 0,
                        filesystem: None,
                        gpt_type: guid_type(&p.kind)?,
                        name: p.name,
                    });
                }
                Ok((Table::Gpt, list))
            }
        }
    }
}

/// Create a new image from an explicit, complete JSON partition plan. All
/// offsets and sizes are bytes. The plan replaces the table in the copy and
/// can describe raw partitions without filesystem signatures. See
/// docs/manual-layout.md for the schema and reserved ranges.
pub fn layout_from_file(
    image: &Path,
    map: &Path,
    destination: &Path,
    sector: u32,
    cancel: &Cancel,
) -> io::Result<Layout> {
    let ss = sector_size(sector)?;
    let input = Snapshot::raw(map)?;
    if !(1..=MAX_PLAN).contains(&input.size) {
        return Err(invalid("partition plan must be between 1 byte and 256 KiB"));
    }
    let mut data = vec![0; input.size as usize];
    View::new(&input.file, 0, input.size, cancel)?.read_at(0, &mut data)?;
    input.check()?;
    let plan: Plan = serde_json::from_slice(&data)
        .map_err(|err| invalid(format!("invalid partition plan: {err}")))?;
    let source = Snapshot::open(image)?;
    let view = View::new(&source.file, 0, source.size, cancel)?;
    let (table, volumes) = plan.volumes(&view, ss)?;
    let (out, layout) = prepare(&source, destination, sector, table, &volumes, cancel)?;
    input.check()?;
    crate::filesystem::publish(out, destination, &source, cancel)?;
    Ok(layout)
}
