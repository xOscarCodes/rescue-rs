use super::*;

pub(super) fn riff(v: &View<'_>) -> Probe {
    let h = read::<12>(v, 0)?;
    let end = 8 + u64::from(le32(&h[4..]));
    let extension = match &h[8..] {
        b"WAVE" => "wav",
        b"AVI " => "avi",
        b"WEBP" => "webp",
        b"ACON" => "ani",
        b"RMID" => "rmi",
        b"CDR " => "cdr",
        other if other.iter().all(|b| b.is_ascii_graphic() || *b == b' ') => "riff",
        _ => return Ok(None),
    };
    let mut pos = 12;
    let (mut metadata, mut media) = (false, false);
    for _ in 0..MAX_RECORDS {
        require!(pos + 8 <= end);
        let chunk = read::<8>(v, pos)?;
        let len = u64::from(le32(&chunk[4..]));
        let kind = &chunk[..4];
        let payload = pos + 8;
        pos = payload + len;
        // Some WAVE writers omit the last data chunk's pad byte and
        // declare the corresponding odd RIFF length.
        if !(extension == "wav" && kind == b"data" && pos == end) {
            pos += len & 1;
        }
        require!(pos <= end);
        let list = kind == b"LIST" && len >= 4;
        match extension {
            "wav" => {
                metadata |= kind == b"fmt " && len >= 16;
                media |= kind == b"data" || (list && read::<4>(v, payload)? == *b"wavl");
            }
            "webp" => media |= matches!(kind, b"VP8 " | b"VP8L" | b"ANMF") && len > 0,
            "avi" => media |= list && read::<4>(v, payload)? == *b"movi",
            _ => media = true,
        }
        if pos == end {
            require!(media && (extension != "wav" || metadata));
            return complete(v, end, extension, Integrity::Structural);
        }
    }
    Ok(None)
}

pub(super) fn mp4(v: &View<'_>) -> Probe {
    let mut pos = 0;
    let mut extension = "mp4";
    let (mut movie, mut metadata, mut media) = (false, false, false);
    for _ in 0..MAX_RECORDS {
        let still = matches!(extension, "heic" | "heif" | "avif");
        let valid = if still {
            metadata && media
        } else {
            movie && media
        };
        if v.len() - pos < 8 {
            if valid {
                return complete(v, pos, extension, Integrity::Structural);
            }
            return truncated();
        }
        let h = read::<8>(v, pos)?;
        let kind = &h[4..];
        if pos > 0
            && !matches!(
                kind,
                b"free"
                    | b"skip"
                    | b"wide"
                    | b"mdat"
                    | b"moov"
                    | b"moof"
                    | b"mfra"
                    | b"sidx"
                    | b"ssix"
                    | b"meta"
                    | b"uuid"
                    | b"pnot"
                    | b"pdin"
                    | b"styp"
                    | b"emsg"
                    | b"prft"
            )
        {
            if valid {
                return complete(v, pos, extension, Integrity::Structural);
            }
            return Ok(None);
        }
        let (len, head) = match be32(&h) {
            // A zero-sized box runs to EOF. The end of a disk slice does
            // not reliably indicate the end of the underlying media file.
            0 => return Ok(None),
            1 => (u64::from_be_bytes(read(v, pos + 8)?), 16),
            n => (u64::from(n), 8),
        };
        require!(len >= head);
        if pos == 0 {
            require!(kind == b"ftyp" && len >= head + 8 && len <= 4096 && len.is_multiple_of(4));
            extension = match &read::<4>(v, head)? {
                b"qt  " => "mov",
                b"M4A " | b"M4B " | b"M4P " => "m4a",
                b"M4V " => "m4v",
                b"heic" | b"heix" | b"hevc" | b"hevx" => "heic",
                b"mif1" | b"msf1" => "heif",
                b"avif" | b"avis" => "avif",
                brand if brand.starts_with(b"3gp") => "3gp",
                brand if brand.starts_with(b"3g2") => "3g2",
                brand if brand.iter().all(|b| b.is_ascii_graphic() || *b == b' ') => "mp4",
                _ => return Ok(None),
            };
        }
        let Some(next) = pos.checked_add(len) else {
            return Ok(None);
        };
        if next > v.len() {
            return truncated();
        }
        movie |= kind == b"moov" && len >= head + 8;
        metadata |= kind == b"meta" && len >= head + 12;
        media |= kind == b"mdat" && len > head;
        pos = next;
    }
    Ok(None)
}
