//! Optional PhotoRec-style signature list, read once before opening an output.
use crate::{Signature, invalid};
use std::{
    io::{self, Read},
    path::Path,
};

fn parse(line: &str) -> Option<Signature> {
    let (key, tail) = line.split_once(char::is_whitespace)?;
    if !(1..=16).contains(&key.len()) || !key.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let (raw, body) = tail.trim_start().split_once(char::is_whitespace)?;
    let offset = if let Some(hex) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
        usize::from_str_radix(hex, 16).ok()?
    } else {
        raw.parse().ok()?
    };
    let mut magic = Vec::new();
    let mut it = body.bytes().peekable();
    while let Some(b) = it.next() {
        match b {
            b'\t' | b' ' | b',' => continue,
            b'#' => break,
            b'\'' | b'"' => {
                let start = magic.len();
                loop {
                    let c = it.next()?;
                    if c == b {
                        break;
                    }
                    let x = if c == b'\\' {
                        match it.next()? {
                            b'n' => b'\n',
                            b'r' => b'\r',
                            b't' => b'\t',
                            b'0' => 0,
                            v => v,
                        }
                    } else {
                        c
                    };
                    magic.push(x);
                }
                if b == b'\'' && magic.len() != start + 1 {
                    return None;
                }
            }
            b'0' if matches!(it.next()?, b'x' | b'X') => {
                let start = magic.len();
                while it.peek().is_some_and(u8::is_ascii_hexdigit) {
                    let hi = (it.next()? as char).to_digit(16)?;
                    let lo = (it.next()? as char).to_digit(16)?;
                    magic.push((hi * 16 + lo) as u8);
                }
                if magic.len() == start {
                    return None;
                }
            }
            _ => return None,
        }
    }
    if magic.is_empty() || magic.len() > 4095 || offset.checked_add(magic.len())? > 65535 {
        return None;
    }
    Some(Signature {
        key: key.to_ascii_lowercase(),
        magic,
        offset,
        structured: false,
    })
}
pub(crate) fn load(path: &Path) -> io::Result<Vec<Signature>> {
    let f = crate::source::Snapshot::open(path)?;
    let mut text = String::new();
    crate::View::new(
        &f.file,
        0,
        f.size.min(512 * 1024 + 1),
        &crate::Cancel::default(),
    )?
    .read_to_string(&mut text)?;
    f.check()?;
    if text.len() > 512 * 1024 {
        return Err(invalid("signature file exceeds 512 KiB"));
    }
    let mut rules = vec![];
    let mut bytes = 0;
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let rule =
            parse(line).ok_or_else(|| invalid(format!("invalid signature on line {}", i + 1)))?;
        bytes += rule.magic.len();
        if rules.len() >= 256 || bytes > 65536 {
            return Err(invalid("at most 256 rules and 64 KiB of signature bytes"));
        }
        rules.push(rule)
    }
    if rules.is_empty() {
        return Err(invalid("empty signature file"));
    }
    Ok(rules)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_rule() {
        let r = parse(r#"foo 0x12 "ABC",0x1234,'\n',"\0" # end"#).unwrap();
        assert_eq!(r.offset, 18);
        assert_eq!(r.magic, b"ABC\x12\x34\n\0");
        for bad in [
            "../x 0 0x01",
            "x 0 0x1",
            "x 1 'two'",
            "y 4 \"",
            "a 65535 0xff",
            "x 0 0x",
            "x 18446744073709551615 0xff",
        ] {
            assert!(parse(bad).is_none())
        }
    }
}
