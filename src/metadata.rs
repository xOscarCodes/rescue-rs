//! Bounded, read-only metadata hints for recovered regular files. Embedded
//! titles and clocks are untrusted. They cannot authenticate a name or date.
use crate::{Cancel, View, source::Snapshot};
use serde::Serialize;
use std::{io, path::Path};
mod callbacks;
mod containers;
mod images;
mod pdf;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct Metadata {
    /// Portable ASCII stem, without a directory or suffix. Not necessarily unique.
    pub suggested_name: Option<String>,
    pub name_source: Option<String>,
    /// ISO 8601 wall time. An absent offset means the time zone is unknown.
    pub date: Option<String>,
    pub date_source: Option<String>,
    /// Seconds since 1970-01-01 UTC only when the source specifies an offset.
    pub unix_seconds: Option<i64>,
}

/// Read one regular file without inspecting adjacent segments. Unsupported
/// or absent fields are None. I/O failures and cancellation are errors.
pub fn read(path: &Path, cancel: &Cancel) -> io::Result<Metadata> {
    cancel.check()?;
    if !path.symlink_metadata()?.is_file() {
        return Err(crate::invalid("expected a regular metadata input file"));
    }
    let input = Snapshot::raw(path)?;
    let v = View::new(&input.file, 0, input.size, cancel)?;
    let out = read_view(&v)?;
    cancel.check()?;
    input.check()?;
    Ok(out)
}

pub(crate) fn read_view(v: &View<'_>) -> io::Result<Metadata> {
    let h = bytes(v, 0, v.len().min(12) as usize)?;
    let mut out = Metadata::default();
    if h.starts_with(b"\x89PNG\r\n\x1a\n") {
        images::png(v, &mut out)?;
    } else if h.starts_with(b"RIFF") && h.len() == 12 {
        containers::riff(v, &h, &mut out)?;
    } else if h.starts_with(b"PK\x03\x04") {
        containers::zip(v, &mut out)?;
    } else if h.starts_with(b"\x1f\x8b\x08") {
        containers::gzip(&bytes(v, 0, v.len().min(65536) as usize)?, &mut out);
    } else if h.starts_with(b"%PDF-") {
        let n = v.len().min(1 << 20);
        pdf::info(&bytes(v, v.len() - n, n as usize)?, &mut out);
    } else if h.starts_with(b"\xff\xd8\xff")
        || h.starts_with(b"II*\0")
        || h.starts_with(b"MM\0*")
        || h.starts_with(b"IIRO\x08\0\0\0")
        || h.starts_with(b"IIU\0")
        || h.starts_with(b"II\xbc\x01")
    {
        images::photo(&bytes(v, 0, v.len().min(512 << 10) as usize)?, &mut out);
    } else {
        callbacks::read(v, &h, &mut out)?;
    }
    Ok(out)
}

fn bytes(v: &View<'_>, at: u64, n: usize) -> io::Result<Vec<u8>> {
    let mut b = vec![0; n];
    v.read_at(at, &mut b)?;
    Ok(b)
}

impl Metadata {
    fn name(&mut self, source: &str, title: &str) {
        let mut stem = String::new();
        let mut gap = false;
        for c in title.chars() {
            if c.is_ascii_alphanumeric() {
                if gap && !stem.is_empty() {
                    if stem.len() >= 79 {
                        break;
                    }
                    stem.push('_');
                }
                gap = false;
                stem.push(c);
                if stem.len() == 80 {
                    break;
                }
            } else {
                gap = true;
            }
        }
        let upper = stem.to_ascii_uppercase();
        if stem.is_empty()
            || matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (upper.len() == 4
                && matches!(&upper[..3], "COM" | "LPT")
                && upper.as_bytes()[3].is_ascii_digit())
        {
            return;
        }
        self.suggested_name = Some(stem);
        self.name_source = Some(source.into());
    }

    fn time(&mut self, source: &str, t: Time) {
        let Time([y, m, d, h, min, s], offset) = t;
        let mut date = format!("{y:04}-{m:02}-{d:02}T{h:02}:{min:02}:{s:02}");
        self.unix_seconds = offset.map(|off| {
            if off == 0 {
                date.push('Z');
            } else {
                date.push_str(&format!(
                    "{}{:02}:{:02}",
                    if off < 0 { '-' } else { '+' },
                    off.abs() / 60,
                    off.abs() % 60
                ));
            }
            let mut days = year_start(y) - year_start(1970) + d - 1;
            for month in 1..m {
                days += month_days(y, month);
            }
            i64::from(days) * 86400 + i64::from(h * 3600 + (min - off) * 60 + s)
        });
        self.date = Some(date);
        self.date_source = Some(source.into());
    }
}

fn year_start(y: i32) -> i32 {
    let n = y - 1;
    365 * n + n / 4 - n / 100 + n / 400
}

fn month_days(y: i32, m: i32) -> i32 {
    match m {
        2 => 28 + i32::from(year_start(y + 1) - year_start(y) == 366),
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => 0,
    }
}

#[derive(Clone, Copy)]
struct Time([i32; 6], Option<i32>);
impl Time {
    fn new(t: [i32; 6], zone: Option<i32>) -> Option<Self> {
        let [y, m, d, h, min, s] = t;
        ((1..=9999).contains(&y)
            && (1..=month_days(y, m)).contains(&d)
            && (0..24).contains(&h)
            && (0..60).contains(&min)
            && (0..60).contains(&s))
        .then_some(Self(t, zone))
    }

    fn digits(b: &[u8], zone: Option<i32>) -> Option<Self> {
        if b.len() != 14 {
            return None;
        }
        Self::new(
            [
                num(&b[..4])?,
                num(&b[4..6])?,
                num(&b[6..8])?,
                num(&b[8..10])?,
                num(&b[10..12])?,
                num(&b[12..])?,
            ],
            zone,
        )
    }

    fn dos(d: u16, t: u16) -> Option<Self> {
        let (d, t) = (i32::from(d), i32::from(t));
        Self::new(
            [
                (d >> 9) + 1980,
                (d >> 5) & 15,
                d & 31,
                t >> 11,
                (t >> 5) & 63,
                (t & 31) * 2,
            ],
            None,
        )
    }

    fn from_unix(seconds: u32) -> Self {
        let mut days = (seconds / 86400) as i32;
        let mut y = 1970;
        while days >= year_start(y + 1) - year_start(y) {
            days -= year_start(y + 1) - year_start(y);
            y += 1;
        }
        let mut m = 1;
        while days >= month_days(y, m) {
            days -= month_days(y, m);
            m += 1;
        }
        let s = (seconds % 86400) as i32;
        Self([y, m, days + 1, s / 3600, s / 60 % 60, s % 60], Some(0))
    }
}

fn num(b: &[u8]) -> Option<i32> {
    if !b.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(b).ok()?.parse().ok()
}

fn zone(b: &[u8]) -> Option<i32> {
    let [sign @ (b'+' | b'-'), _, _, b':', _, _] = b else {
        return None;
    };
    let (h, m) = (num(&b[1..3])?, num(&b[4..])?);
    (m < 60 && h * 60 + m <= 840).then_some((h * 60 + m) * if *sign == b'-' { -1 } else { 1 })
}
