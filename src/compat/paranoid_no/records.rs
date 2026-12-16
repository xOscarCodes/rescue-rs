//! Record-oriented data checks from TestDisk file_{ab,abr,bld,emf,evt,oci,
//! psp}.c (GPL-2.0-or-later, see NOTICE).
use super::{Check, Grid, Reader, be32, le16, le32, streams::record};
use std::io;

pub(super) enum Layout {
    AddressBook,
    Brush,
    Blender { wide: bool, little: bool },
    Metafile,
    EventLog,
    OpenCanvas,
    PaintShop,
}

fn canvas(h: &[u8]) -> bool {
    h[0] == b'O' && h[1..4].iter().all(u8::is_ascii_uppercase)
}

pub(super) fn header(key: &str, h: &[u8], len: usize) -> Option<Check> {
    use Layout::*;
    let (layout, start) = match key {
        "ab" if h.len() >= 8 && be32(&h[4..]) >= 8 => (AddressBook, u64::from(be32(&h[4..]))),
        "abr" if h.len() >= 16 => {
            // Validate every complete record header in the first sector.
            let start = 16 + u64::from(be32(&h[12..]));
            if start > len as u64 {
                return None;
            }
            let mut pos = start;
            while pos + 12 < h.len().min(512) as u64 {
                let entry = &h[pos as usize..];
                if !entry.starts_with(b"8BIM") {
                    return None;
                }
                pos += 12 + u64::from(be32(&entry[8..]));
            }
            (Brush, start)
        }
        "blend" if h.len() >= 9 && matches!(h[7], b'_' | b'-') => (
            Blender {
                wide: h[7] == b'-',
                little: h[8] == b'v',
            },
            12,
        ),
        "emf"
            if h.len() >= 88
                && le32(h) == 1
                && le32(&h[48..]) >= 88
                && le16(&h[58..]) == 0
                && le32(&h[4..]) >= 52
                && h[4] & 3 == 0 =>
        {
            (Metafile, u64::from(le32(&h[4..])))
        }
        "evt" if h.len() >= 52 && le32(&h[48..]) >= 8 => (EventLog, 48),
        // The full OPIM registration fixes the first payload at 48 bytes.
        "oci" if h.len() >= 64 && canvas(&h[56..]) => (OpenCanvas, 56),
        "psp" if h.get(36..40)? == b"~BK\0" => {
            if le16(&h[32..]) < 4 {
                return Some(Check::UntilNext);
            }
            (PaintShop, 36)
        }
        _ => return None,
    };
    Some(Check::Records(layout, start))
}

enum Step {
    Advance(u64),
    Stop,
    Error,
}

impl Layout {
    pub(super) fn scan(self, r: &mut Reader<'_>, pos: u64, grid: Grid) -> io::Result<u64> {
        use Layout::*;
        // All seven callbacks require a byte beyond the record header.
        match self {
            AddressBook | Metafile | EventLog | OpenCanvas => self.walk::<9>(r, pos, grid),
            Brush => self.walk::<13>(r, pos, grid),
            Blender { wide: false, .. } => self.walk::<21>(r, pos, grid),
            Blender { wide: true, .. } => self.walk::<25>(r, pos, grid),
            PaintShop => self.walk::<11>(r, pos, grid),
        }
    }

    fn walk<const N: usize>(self, r: &mut Reader<'_>, mut pos: u64, grid: Grid) -> io::Result<u64> {
        while pos + N as u64 <= r.len as u64 {
            let buf = record::<N>(r, pos as usize, grid)?;
            match self.step(&buf[..N - 1]) {
                Step::Advance(n) => pos += n,
                Step::Stop => return Ok(pos + N as u64),
                Step::Error => return Ok(0),
            }
        }
        Ok(r.len as u64)
    }

    // In every advancing branch the size includes a nonempty header or
    // has a checked minimum. DC_STOP keeps the current block. Only the
    // malformed EMF branch returns DC_ERROR and discards the estimate.
    fn step(&self, h: &[u8]) -> Step {
        use Layout::*;
        let n = match self {
            AddressBook if &h[..2] == b"LJ" && h[3] == 0 && be32(&h[4..]) >= 8 => {
                u64::from(be32(&h[4..]))
            }
            Brush if h.starts_with(b"8BIM") => 12 + u64::from(be32(&h[8..])),
            Blender { little, .. } if !h.starts_with(b"ENDB") => {
                let size = if *little {
                    le32(&h[4..])
                } else {
                    be32(&h[4..])
                };
                h.len() as u64 + u64::from(size)
            }
            Metafile => {
                let n = le32(&h[4..]);
                if !(8..=1 << 20).contains(&n) || !n.is_multiple_of(4) {
                    return Step::Error;
                }
                if le32(h) == 14 {
                    return Step::Stop;
                }
                u64::from(n)
            }
            EventLog
                if le32(h) >= 8
                    && matches!(
                        &h[4..],
                        b"LfLe"
                            | b"\x11\x11\x11\x11"
                            | b"\x22\x22\x22\x22"
                            | b"\x33\x33\x33\x33"
                            | b"\x44\x44\x44\x44"
                    ) =>
            {
                u64::from(le32(h))
            }
            OpenCanvas if canvas(h) => 8 + u64::from(le32(&h[4..])),
            PaintShop if h.starts_with(b"~BK\0") => 10 + u64::from(le32(&h[6..])),
            _ => return Step::Stop,
        };
        Step::Advance(n)
    }
}
