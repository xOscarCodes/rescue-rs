//! On-disk FILE records. Interpret all offsets only after applying the fixups.
use super::{bad, le16, le32, le64};
use std::io;

pub(super) const LIST: u32 = 0x20;
pub(super) const NAME: u32 = 0x30;
pub(super) const DATA: u32 = 0x80;
pub(super) const BITMAP: u32 = 0xb0;
pub(super) const NUMBER: u64 = (1 << 48) - 1;

pub(super) struct Attribute {
    pub ty: u32,
    pub name: Vec<u8>,
    pub instance: u16,
    pub owner: u64,
    pub flags: u16,
    pub raw: Vec<u8>,
}

impl Attribute {
    fn parse(raw: &[u8], owner: u64) -> io::Result<Self> {
        let flags = le16(raw, 12);
        let header = match raw[8] {
            0 => 24,
            1 if flags & 0x80ff != 0 => 72,
            1 => 64,
            _ => return Err(bad("invalid attribute form")),
        };
        if raw.len() < header {
            return Err(bad("truncated attribute header"));
        }
        let offset = le16(raw, if raw[8] == 0 { 20 } else { 32 }) as usize;
        if !(header..=raw.len()).contains(&offset) {
            return Err(bad("invalid attribute value offset"));
        }
        let name = if raw[9] == 0 {
            Vec::new()
        } else {
            let start = le16(raw, 10) as usize;
            let end = start + 2 * raw[9] as usize;
            if start < header || end > offset {
                return Err(bad("invalid attribute name bounds"));
            }
            raw[start..end].to_vec()
        };
        if raw[8] == 0 && le32(raw, 16) as usize > raw.len() - offset {
            return Err(bad("truncated resident data"));
        }
        Ok(Self {
            ty: le32(raw, 0),
            name,
            instance: le16(raw, 14),
            owner,
            flags,
            raw: raw.to_vec(),
        })
    }

    pub fn value(&self) -> Option<&[u8]> {
        if self.raw[8] != 0 {
            return None;
        }
        let start = le16(&self.raw, 20) as usize;
        Some(&self.raw[start..start + le32(&self.raw, 16) as usize])
    }

    pub fn vcn(&self) -> u64 {
        if self.raw[8] == 0 {
            0
        } else {
            le64(&self.raw, 16)
        }
    }

    pub fn size(&self) -> u64 {
        match self.value() {
            Some(bytes) => bytes.len() as u64,
            None => le64(&self.raw, 48),
        }
    }
}

pub(super) struct Record {
    pub number: u64,
    pub seq: u16,
    pub deleted: bool,
    pub directory: bool,
    pub restricted: bool,
    pub base: u64,
    pub attrs: Vec<Attribute>,
}

pub(super) struct FileName {
    pub parent: u64,
    pub name: String,
}

pub(super) fn label(bytes: &[u8]) -> String {
    let units = bytes.as_chunks::<2>().0.iter().map(|b| le16(b, 0));
    let name: String = char::decode_utf16(units)
        .map(|ch| match ch {
            Ok(c) if !crate::filesystem::unsafe_label_char(c) && c != ':' => c,
            _ => char::REPLACEMENT_CHARACTER,
        })
        .collect();
    if matches!(name.as_str(), "." | "..") {
        "_".to_owned()
    } else {
        name
    }
}

impl Record {
    pub fn decode(buf: Vec<u8>, number: u64) -> io::Result<Self> {
        Self::parse(buf, number, false)
    }

    // A mirror donor must also have well-formed attributes that listing
    // doesn't use, including $VOLUME_INFORMATION and $SECURITY_DESCRIPTOR.
    pub fn for_repair(buf: &[u8], number: u64) -> io::Result<Self> {
        Self::parse(buf.to_vec(), number, true)
    }

    fn parse(mut buf: Vec<u8>, number: u64, all: bool) -> io::Result<Self> {
        if buf.len() < 512 || &buf[..4] != b"FILE" || le32(&buf, 28) as usize != buf.len() {
            return Err(bad("invalid FILE record header"));
        }
        // The multi-sector transfer stride is 512, even on 4K-sector volumes.
        let usa = le16(&buf, 4) as usize;
        let count = le16(&buf, 6) as usize;
        if usa < 42
            || !usa.is_multiple_of(2)
            || count != 1 + buf.len() / 512
            || usa + 2 * count > 510
        {
            return Err(bad("invalid update sequence array"));
        }
        let usn = le16(&buf, usa);
        if usn == 0 || usn == 0xffff {
            return Err(bad("invalid update sequence number"));
        }
        for i in 1..count {
            let tail = 512 * i - 2;
            if le16(&buf, tail) != usn {
                return Err(bad("torn FILE record"));
            }
            buf.copy_within(usa + i * 2..usa + i * 2 + 2, tail);
        }
        let mut at = le16(&buf, 20) as usize;
        let used = le32(&buf, 24) as usize;
        // mkntfs preformats unused slots in a large mirrored cluster with
        // an ordinal sequence number but a blank record number. Only the
        // mirror checker accepts this, and also checks the allocation bit.
        let unused = all
            && number >= 16
            && u64::from(le16(&buf, 16)) == number
            && le16(&buf, 18) == 0
            && le16(&buf, 22) == 0
            && le64(&buf, 32) == 0
            && le32(&buf, 44) == 0;
        if at < usa + 2 * count
            || !at.is_multiple_of(8)
            || used > buf.len()
            || (usa >= 48 && le32(&buf, 44) as u64 != number && !unused)
        {
            return Err(bad("inconsistent FILE record"));
        }
        let flags = le16(&buf, 22);
        let mut attrs = Vec::new();
        let mut restricted = false;
        loop {
            if at + 4 > used {
                return Err(bad("missing end of attributes"));
            }
            let ty = le32(&buf, at);
            if ty == u32::MAX {
                break;
            }
            if at + 24 > used || ty == 0 {
                return Err(bad("truncated attribute"));
            }
            let len = le32(&buf, at + 4) as usize;
            if len < 24 || !len.is_multiple_of(8) || len > used - at {
                return Err(bad("invalid attribute length"));
            }
            restricted |= ty == 0xc0;
            if all || matches!(ty, 0x10 | LIST | NAME | DATA | BITMAP) {
                let attr = Attribute::parse(&buf[at..at + len], number)?;
                if ty == 0x10 {
                    let bytes = attr
                        .value()
                        .filter(|v| v.len() >= 36)
                        .ok_or_else(|| bad("invalid standard information"))?;
                    restricted |= le32(bytes, 32) & 0x4400 != 0;
                }
                if all || ty != 0x10 {
                    attrs.push(attr);
                }
            }
            at += len;
        }
        Ok(Self {
            number,
            seq: le16(&buf, 16),
            deleted: flags & 1 == 0,
            directory: flags & 2 != 0,
            base: le64(&buf, 32),
            attrs,
            restricted,
        })
    }

    pub fn name(&self) -> Option<FileName> {
        // Prefer the long name over a DOS alias. An MFT entry may have several hard links.
        let b = self
            .attrs
            .iter()
            .filter(|a| a.ty == NAME && a.name.is_empty())
            .filter_map(Attribute::value)
            .filter(|v| {
                v.len() >= 66 && v[64] > 0 && v[65] <= 3 && v.len() >= 66 + 2 * v[64] as usize
            })
            .min_by_key(|v| v[65] == 2)?;
        Some(FileName {
            parent: le64(b, 0),
            name: label(&b[66..66 + 2 * b[64] as usize]),
        })
    }

    pub fn select(&self, ty: u32) -> Vec<&Attribute> {
        self.attrs
            .iter()
            .filter(|a| a.ty == ty && a.name.is_empty())
            .collect()
    }

    pub fn reference(&self) -> u64 {
        self.number | ((self.seq as u64) << 48)
    }
}

// The key also includes the owner and instance to distinguish repeated file names.
// Continuation extents can have zero in the list's instance field.
#[derive(Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Key {
    pub ty: u32,
    pub name: Vec<u8>,
    pub vcn: u64,
    pub owner: u64,
    pub instance: u16,
}
impl Key {
    pub fn of(a: &Attribute) -> Self {
        Self {
            ty: a.ty,
            name: a.name.clone(),
            vcn: a.vcn(),
            owner: a.owner,
            instance: if a.vcn() == 0 { a.instance } else { 0 },
        }
    }
}

pub(super) fn references(mut bytes: &[u8]) -> io::Result<Vec<(Key, u64)>> {
    let mut out = Vec::new();
    while !bytes.is_empty() {
        if bytes.len() < 26 {
            return Err(bad("short attribute list"));
        }
        let len = le16(bytes, 4) as usize;
        let count = bytes[6] as usize;
        let start = bytes[7] as usize;
        if len < 26
            || !len.is_multiple_of(8)
            || len > bytes.len()
            || (count > 0 && (start < 26 || start + 2 * count > len))
        {
            return Err(bad("invalid attribute list entry"));
        }
        let ty = le32(bytes, 0);
        if matches!(ty, NAME | DATA | BITMAP) {
            let reference = le64(bytes, 16);
            let vcn = le64(bytes, 8);
            out.push((
                Key {
                    ty,
                    name: if count == 0 {
                        Vec::new()
                    } else {
                        bytes[start..start + 2 * count].to_vec()
                    },
                    vcn,
                    owner: reference & NUMBER,
                    instance: if vcn == 0 { le16(bytes, 24) } else { 0 },
                },
                reference,
            ));
        }
        bytes = &bytes[len..];
    }
    Ok(out)
}
