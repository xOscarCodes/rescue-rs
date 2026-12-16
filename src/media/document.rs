use super::*;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};

fn byte(reader: &mut impl Read) -> io::Result<u8> {
    let mut b = [0];
    reader.read_exact(&mut b)?;
    Ok(b[0])
}

// RTF groups may contain escaped braces and arbitrary bytes after a binary
// control word. Neither contributes to the nesting depth.
pub(super) fn rtf(v: &View<'_>) -> Probe {
    let mut reader = BufReader::with_capacity(4096, v.clone());
    require!(read::<1>(v, 5)?[0] == b'1');
    reader.seek(SeekFrom::Start(6))?;
    let mut depth = 1;
    let mut p = 6;
    while p < 128 << 20 {
        let c = byte(&mut reader)?;
        p += 1;
        match c {
            b'{' => {
                depth += 1;
                require!(depth < 65536);
            }
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return found(v, "rtf", p);
                }
            }
            b'\\' => {
                let first = byte(&mut reader)?;
                p += 1;
                if first == b'\'' {
                    require!(
                        byte(&mut reader)?.is_ascii_hexdigit()
                            && byte(&mut reader)?.is_ascii_hexdigit()
                    );
                    p += 2;
                } else if first.is_ascii_alphabetic() {
                    let mut word = [0; 32];
                    word[0] = first;
                    let mut len = 1;
                    while let Some(&next) = reader.fill_buf()?.first() {
                        if !next.is_ascii_alphabetic() {
                            break;
                        }
                        require!(len < 32);
                        word[len] = next;
                        len += 1;
                        reader.consume(1);
                        p += 1;
                    }
                    if &word[..len] == b"bin" {
                        let mut count = 0u64;
                        let mut digits = 0;
                        while let Some(&next) = reader.fill_buf()?.first() {
                            if !next.is_ascii_digit() {
                                break;
                            }
                            count = count * 10 + u64::from(next - b'0');
                            digits += 1;
                            require!(count <= 128 << 20 && digits <= 10);
                            reader.consume(1);
                            p += 1;
                        }
                        require!(digits > 0);
                        if reader.fill_buf()?.first() == Some(&b' ') {
                            p += 1;
                        }
                        p += count;
                        reader.seek(SeekFrom::Start(p))?;
                    }
                }
            }
            0 => return Ok(None),
            _ => {}
        }
    }
    Ok(None)
}
