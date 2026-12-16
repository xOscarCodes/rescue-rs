use super::*;

type Clock = (&'static str, Time);

fn stamp(label: &'static str, seconds: u32) -> Option<Clock> {
    (seconds != 0).then(|| (label, Time::from_unix(seconds)))
}

pub(super) fn filetime(label: &'static str, ticks: u64) -> Option<Clock> {
    let seconds = (ticks / 10_000_000).checked_sub(11_644_473_600)?;
    stamp(label, seconds.try_into().ok()?)
}

// The Palm resource database header includes a 16-bit version at 34.
// Creation starts at 36 and modification at 40. Reading at 38, as in
// file_prc.c, combines the low and high halves of two different fields.
pub(super) fn palm(b: &[u8], size: u64) -> Option<Clock> {
    if b[33] & 1 == 0 || b.get(68..76)? != [0; 8] {
        return None;
    }
    let mut lower = b.len() as u64;
    for resource in b[78..].as_chunks::<10>().0 {
        let at = u64::from(be32(resource, 6)?);
        if !(lower..size).contains(&at) {
            return None;
        }
        lower = at + 1;
    }
    // Palm tools have used both the 1904 and 1970 epochs. The high bit
    // distinguishes the usual encodings for modern dates. Neither carries
    // a time zone, so never restore host mtimes using this convention.
    let raw = be32(b, 40)?;
    let created = be32(b, 36)?;
    if created != 0 && (raw ^ created) >> 31 != 0 {
        return None;
    }
    let (source, seconds) = match raw {
        0 | u32::MAX => return None,
        0x8000_0000.. => ("Palm PRC modification (1904 epoch)", raw - 2_082_844_800),
        _ => ("Palm PRC modification (1970 epoch)", raw),
    };
    let mut time = Time::from_unix(seconds);
    time.1 = None;
    Some((source, time))
}

pub(super) fn read(b: &[u8], size: u64) -> Option<Clock> {
    if b.starts_with(b"QFI\xfb\0\0\0\x01") && size >= 48 && b[32] >= 9 && b[32] <= 21 && b[33] > 0 {
        stamp("QCOW v1 mtime", be32(b, 20)?)
    } else if b.starts_with(b"LPKSHHRH") && b.get(9..12)? == [0; 3] {
        let header = le64(b, 88)?;
        if header < 272 || header.checked_add(le64(b, 96)?)? > size || b[16] > 2 {
            return None;
        }
        stamp(
            "systemd journal head entry",
            (le64(b, 184)? / 1_000_000).try_into().ok()?,
        )
    } else if b.starts_with(b"regf") && size >= 4096 && le32(b, 20)? == 1 && le32(b, 28)? <= 1 {
        filetime("Registry hive modification", le64(b, 12)?)
    } else if b.starts_with(b"\x30\x26\xb2\x75\x8e\x66\xcf\x11\xa6\xd9\0\xaa\0\x62\xce\x6c") {
        asf(b, size)
    } else if b.starts_with(b"MZ") {
        let time = le32(pe::header(b)?, 8)?;
        // The COFF specification reserves all ones as an absent time.
        if time == u32::MAX {
            return None;
        }
        stamp("PE COFF TimeDateStamp", time)
    } else if b.starts_with(b"\x60\xea") {
        let len = usize::from(le16(b, 2)?);
        let hdr = b.get(4..4 + len)?;
        if !(32..=2600).contains(&len)
            || usize::from(hdr[0]) + 2 > len
            || hdr[0] < 30
            || hdr[2] > hdr[1]
            || hdr[1] > 12
            || hdr[3] != 2
            || hdr[4] & 1 != 0
            || hdr[6] != 2
            || crc32fast::hash(hdr) != le32(b, 4 + len)?
        {
            return None;
        }
        stamp(
            "Unix ARJ latest archive time",
            le32(hdr, 8)?.max(le32(hdr, 12)?),
        )
    } else if size >= 1024
        && b.starts_with(&1u32.to_le_bytes())
        && matches!(le32(b, 24)?, 60011 | 60012)
    {
        stamp("dump tape date", le32(b, 4)?)
    } else if b.get(2..4)? == b"\r\n"
        && b.get(8..12)? == b"c\0\0\0"
        && matches!(
            le16(b, 0)?,
            0x4e99
                | 0xc687
                | 0xeb2a
                | 0xed2d
                | 0xf23b
                | 0xf26d
                | 0xf2b3
                | 0xf2d1
                | 0xf303
                | 0x0c3b
                | 0x0c4f
                | 0x0c6c
        )
    {
        // CPython 3.3 and later have a different header.
        stamp("PYC source mtime", le32(b, 4)?)
    } else if fat_dir(b) {
        Some((
            "FAT directory modification",
            Time::dos(le16(b, 24)?, le16(b, 22)?)?,
        ))
    } else {
        calendar(b, size)
    }
}

fn asf(b: &[u8], size: u64) -> Option<Clock> {
    let n = le32(b, 24)?;
    if n < 4 || b.get(28..30)? != [1, 2] {
        return None;
    }
    let length = le64(b, 16)?;
    let mut data = b.get(30..usize::try_from(length).ok()?)?;
    let mut time = None;
    for _ in 0..n {
        let len = usize::try_from(le64(data, 16)?).ok()?;
        if len < 24 {
            return None;
        }
        let (obj, rest) = data.split_at_checked(len)?;
        if obj.starts_with(b"\xa1\xdc\xab\x8c\x47\xa9\xcf\x11\x8e\xe4\0\xc0\x0c\x20\x53\x65") {
            if time.is_some() || !(length..=size).contains(&le64(obj, 40)?) {
                return None;
            }
            time = Some(le64(obj, 48)?);
        }
        data = rest;
    }
    if !data.is_empty() {
        return None;
    }
    filetime("ASF File Properties creation", time?)
}

fn formatted(b: &[u8], pattern: &[u8], zone: Option<i32>) -> Option<Time> {
    let mut digits = [0; 14];
    let mut pos = 0;
    for (&value, &key) in b.get(..pattern.len())?.iter().zip(pattern) {
        if key == b'#' {
            *digits.get_mut(pos)? = value;
            pos += 1;
        } else if value != key {
            return None;
        }
    }
    Time::digits(&digits[..pos], zone)
}

fn calendar(b: &[u8], size: u64) -> Option<Clock> {
    let (source, time) = match b.get(..4)? {
        b"\x02dss" | b"\x03ds2" if size >= 512 => {
            let dates = b.get(38..62)?;
            if !dates.iter().all(u8::is_ascii_digit) {
                return None;
            }
            let century = if dates[0] >= b'8' { b"19" } else { b"20" };
            let date = [century.as_slice(), &dates[..12]].concat();
            (
                if b[0] == 2 {
                    "DSS creation"
                } else {
                    "DS2 creation"
                },
                Time::digits(&date, None)?,
            )
        }
        b"DDF\x03" | b"DDF\x04" | b"DDF\x05" if size >= 512 => {
            match (b[3], le32(b, 16)?, le32(b, 24)?) {
                (5, 48 | 64 | 96 | 128, 512..=4096) | (3 | 4, 48 | 96, 512) => (),
                _ => return None,
            }
            (
                "DDF master header",
                formatted(&b[63..80], b"####-##-##_######", None)?,
            )
        }
        b"SDPX" | b"XPDS" if b.get(8..16)? == b"V1.0\0\0\0\0" => {
            let len = if b[0] == b'S' {
                be32(b, 16)?
            } else {
                le32(b, 16)?
            };
            if !(768..=size).contains(&u64::from(len)) {
                return None;
            }
            (
                "DPX creation",
                formatted(&b[136..], b"####:##:##:##:##:##", None)?,
            )
        }
        b"\x03\x01\0\0" | b"\x03\x02\0\0" if size >= 10240 && b[4..8] == [0; 4] => {
            let y = i32::from(le16(b, 8)?);
            if !(1961..=2099).contains(&y) {
                return None;
            }
            (
                "SP3 examination",
                Time::new(
                    [
                        y,
                        b[10].into(),
                        b[11].into(),
                        b[12].into(),
                        b[13].into(),
                        b[14].into(),
                    ],
                    None,
                )?,
            )
        }
        b"R&S\x1a" if b.starts_with(b"R&S\x1a\x11\x01\x01\0") && le32(b, 8)? == le32(b, 12)? => {
            let d = b.get(16..40)?;
            let m = b"JanFebMarAprMayJunJulAugSepOctNovDec"
                .as_chunks::<3>()
                .0
                .iter()
                .position(|m| m == &d[..3])? as i32
                + 1;
            if [d[3], d[6], d[11], d[14], d[17]] != *b"   ::" || !matches!(d[20], 0 | b' ') {
                return None;
            }
            let day = num(d[4..6].trim_ascii_start())?;
            (
                "Steuer header",
                Time::new(
                    [
                        num(&d[7..11])?,
                        m,
                        day,
                        num(&d[12..14])?,
                        num(&d[15..17])?,
                        num(&d[18..20])?,
                    ],
                    None,
                )?,
            )
        }
        b"BEGI" if b.starts_with(b"BEGIN:VCALENDAR") => ("iCalendar DTSTART", calendar_start(b)?),
        b"SIMP" if size >= 2880 && b.starts_with(b"SIMPLE  =") => ("FITS CREA_DAT", fits(b)?),
        _ => return None,
    };
    Some((source, time))
}

fn calendar_start(b: &[u8]) -> Option<Time> {
    let mut lines = b.split_inclusive(|&c| c == b'\n').map(|s| {
        s.strip_suffix(b"\n")
            .map(|s| s.strip_suffix(b"\r").unwrap_or(s))
    });
    if lines.next()?? != b"BEGIN:VCALENDAR" {
        return None;
    }
    for line in lines {
        let line = line?;
        if line == b"END:VCALENDAR" || line.contains(&0) {
            break;
        }
        let Some(value) = line.strip_prefix(b"DTSTART") else {
            continue;
        };
        let split = value.iter().position(|&c| c == b':')?;
        let key = &value[..split];
        if !key.is_empty()
            && !(key.starts_with(b";TZID=") && key.len() > 6)
            && key != b";VALUE=DATE-TIME"
        {
            return None;
        }
        let value = &value[split + 1..];
        let zone = match value.len() {
            15 => None,
            16 if value[15] == b'Z' && !key.starts_with(b";TZID=") => Some(0),
            _ => return None,
        };
        return formatted(value, b"########T######", zone);
    }
    None
}

fn fits(b: &[u8]) -> Option<Time> {
    let mut date = None;
    for card in b.as_chunks::<80>().0 {
        if card.starts_with(b"END     ") {
            return date;
        }
        if let Some(value) = card.strip_prefix(b"CREA_DAT=") {
            let raw = value.trim_ascii_start().strip_prefix(b"'")?;
            if raw.get(19)? != &b'\'' || date.is_some() {
                return None;
            }
            date = Some(formatted(raw, b"####-##-##T##:##:##", None)?);
        }
    }
    None
}
