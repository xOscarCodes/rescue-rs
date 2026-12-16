//! Explicit PhotoRec signature list. See src/file_sig.c in the revision in
//! NOTICE and docs/custom-signatures.md for syntax and intentional limits.
use crate::{Signature, invalid};
use std::{io, path::Path};

const MAX_PATTERN: usize = 4095;
const MAX_END: usize = 65535;

fn offset(input: &mut &[u8]) -> Option<usize> {
    // str_uint leaves the cursor untouched at a quoted pattern, with offset 0.
    let radix = match *input {
        [b'"' | b'\'' | b',', ..] => return Some(0),
        [b'0', b'x' | b'X', tail @ ..] => {
            *input = tail;
            16
        }
        _ => 10,
    };
    let digits = input
        .iter()
        .take_while(|&&b| char::from(b).is_digit(radix))
        .count();
    let digits = std::str::from_utf8(input.split_off(..digits)?).ok()?;
    usize::from_str_radix(digits, radix)
        .ok()
        .filter(|&n| n <= MAX_END)
}

fn quoted_byte(input: &mut &[u8]) -> Option<u8> {
    let byte = *input.split_off_first()?;
    if byte != b'\\' {
        return Some(byte);
    }
    Some(match *input.split_off_first()? {
        b'b' => 8,
        b'n' => b'\n',
        b'r' => b'\r',
        b't' => b'\t',
        b'0' => 0,
        v => v,
    })
}

fn skip_line(input: &mut &[u8]) {
    *input = input.splitn(2, |&b| b == b'\n').nth(1).unwrap_or_default();
}

fn rule(input: &mut &[u8]) -> Option<Signature> {
    let len = input
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric())
        .count();
    if !(1..=16).contains(&len) || !matches!(input.get(len), Some(b' ' | b'\t')) {
        return None;
    }
    let key = std::str::from_utf8(input.split_off(..len)?)
        .ok()?
        .to_ascii_lowercase();
    while matches!(input.first(), Some(b' ' | b'\t')) {
        *input = &input[1..];
    }
    let offset = offset(input)?;
    // Consume one bounded slot per decoded byte, even inside a long token.
    let mut pattern = [0; MAX_PATTERN];
    let mut out = pattern.iter_mut();
    while let Some(&byte) = input.split_off_first() {
        match byte {
            b'\n' => break,
            b'#' => {
                skip_line(input);
                break;
            }
            b'\t' | b' ' | b'\r' | b',' => continue,
            b'\'' => {
                *out.next()? = quoted_byte(input)?;
                *input = input.strip_prefix(b"'")?;
            }
            b'"' => {
                while input.first()? != &b'"' {
                    *out.next()? = quoted_byte(input)?;
                }
                *input = &input[1..];
            }
            b'0' if matches!(input.split_off_first()?, b'x' | b'X') => {
                let left = out.len();
                // Consume complete pairs so adjacent blocks (0x410x42) work.
                while let [hi, lo, tail @ ..] = *input
                    && let Some(hi) = char::from(*hi).to_digit(16)
                    && let Some(lo) = char::from(*lo).to_digit(16)
                {
                    *out.next()? = (hi * 16 + lo) as u8;
                    *input = tail;
                }
                if out.len() == left {
                    return None;
                }
            }
            _ => return None,
        }
    }
    let size = MAX_PATTERN - out.len();
    if size == 0 || offset + size > MAX_END {
        return None;
    }
    Some(Signature {
        key,
        magic: pattern[..size].to_vec(),
        offset,
        structured: false,
    })
}

fn parse(data: &[u8]) -> io::Result<Vec<Signature>> {
    if data.contains(&0) {
        return Err(invalid(r"literal NUL in signature file, use \0 or 0x00"));
    }
    let mut input = data;
    let mut rules = vec![];
    let mut bytes = 0;
    while let Some(&byte) = input.first() {
        match byte {
            b' ' | b'\t' | b'\r' | b'\n' => input = &input[1..],
            b'#' => skip_line(&mut input),
            _ => {
                let start = data.len() - input.len();
                let sig = rule(&mut input).ok_or_else(|| {
                    let line = 1 + memchr::memchr_iter(b'\n', &data[..start]).count();
                    invalid(format!("invalid signature on line {line}"))
                })?;
                bytes += sig.magic.len();
                if rules.len() >= 256 || bytes > 65536 {
                    return Err(invalid("at most 256 rules and 64 KiB of signature bytes"));
                }
                rules.push(sig)
            }
        }
    }
    if rules.is_empty() {
        return Err(invalid("empty signature file"));
    }
    Ok(rules)
}

pub(crate) fn load(path: &Path) -> io::Result<Vec<Signature>> {
    let f = crate::source::Snapshot::raw(path)?;
    if f.size > 512 * 1024 {
        return Err(invalid("signature file exceeds 512 KiB"));
    }
    let mut data = vec![0; f.size as usize];
    crate::View::new(&f.file, 0, f.size, &crate::Cancel::default())?.read_at(0, &mut data)?;
    f.check()?;
    parse(&data)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_rule() {
        let rules = parse(br#"foo 0x12 "ABC",0x1234,'\n',"\0" # end"#).unwrap();
        assert_eq!(rules[0].offset, 18);
        assert_eq!(rules[0].magic, b"ABC\x12\x34\n\0");
        for bad in [
            "../x 0 0x01",
            "x 0 0x1",
            "x 1 'two'",
            "y 4 \"",
            "a 65535 0xff",
            "x 0 0x",
            "x 18446744073709551615 0xff",
        ] {
            assert!(parse(bad.as_bytes()).is_err(), "{bad:?}")
        }
    }

    #[test]
    fn reject_the_entire_file_on_a_bad_rule() {
        for bad in [
            "# comments only",
            r"x 0 0x001",
            r"x 0 0x00,0x",
            r"x 0 0x00,'\",
            r"x 0 0x00,'ab'",
            "x 0 \"A\0B\"",
            "x 0 \"\"",
            "x 0x10000 0x01",
            "x 0xffffffffffffffffffffffff 0xff",
            "x 0 \"ok\"\ny 0 0x1",
            "a/b 0 0xff",
            r"a\b 0 0xff",
            "a.b 0 0xff",
            "abcdefghij1234567 0 0xff",
            "é 0 0xff",
        ] {
            assert!(parse(bad.as_bytes()).is_err(), "{bad:?}");
        }
        let err = parse(b"# text\nx 0 \"a\nb\"\n\nb 0 \"bad").unwrap_err();
        assert!(err.to_string().contains("line 5"));
    }

    #[test]
    fn enforce_per_rule_and_aggregate_limits() {
        let full = "a".repeat(MAX_PATTERN);
        let valid = format!("a 61440 \"{full}\"\n");
        assert_eq!(parse(valid.as_bytes()).unwrap()[0].magic.len(), MAX_PATTERN);
        for bad in [
            format!("a 61441 \"{full}\""),
            format!("a 0 \"{full}a\""),
            format!("a 0 \"{full}\",'b'"),
            format!("a 0 0x{}", "ab".repeat(MAX_PATTERN + 1)),
        ] {
            assert!(parse(bad.as_bytes()).is_err());
        }
        let rules = "a 0 'x'\n".repeat(256);
        assert_eq!(parse(rules.as_bytes()).unwrap().len(), 256);
        assert!(parse((rules + "a 0 'x'").as_bytes()).is_err());
        let bytes = valid.repeat(16) + "a 1 \"abcdefghijklmnop\"";
        assert_eq!(parse(bytes.as_bytes()).unwrap().len(), 17);
        assert!(parse((bytes + "'x'").as_bytes()).is_err());
    }

    #[test]
    fn read_only_the_named_file_with_bounded_size() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("rules.E01");
        std::fs::create_dir(path.with_extension("E02"))?;
        let mut data = b"  ABCDEFGHIJ123456 0 '\\0' # padding".to_vec();
        data.resize(512 * 1024, b' ');
        std::fs::write(&path, &data)?;
        let rules = load(&path)?;
        assert_eq!(rules[0].key, "abcdefghij123456");
        assert_eq!(rules[0].magic, [0]);
        data.push(b' ');
        std::fs::write(&path, data)?;
        assert!(load(&path).is_err());
        Ok(())
    }
}
