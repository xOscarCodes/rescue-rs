//! CPython cache files and older application formats. Walk marshal records without loading Python,
//! constructing Python objects, decoding opcodes or executing any content.
use crate::View;
use std::io::{self, BufReader, Read};

mod legacy;
#[cfg(test)]
mod tests;

const MAX_DEPTH: u8 = 64;
const MAX_OBJECTS: u32 = 500_000;
const MAX_LENGTH: u64 = 256 << 20;

enum Error {
    Invalid,
    Read(io::Error),
}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Read(e)
    }
}
type Result<T> = std::result::Result<T, Error>;

fn require(condition: bool) -> Result<()> {
    condition.then_some(()).ok_or(Error::Invalid)
}

// Cache magic numbers describe a code object layout, independently of
// the marshal format version. Do not infer a layout for unknown magics.
fn version(magic: u16) -> Result<u16> {
    Ok(match magic {
        20121 => 105,
        50428 => 106,
        50823 => 200,
        60202 => 201,
        60717 => 202,
        62011 => 203,
        62061 => 204,
        62131 => 205,
        62161 => 206,
        62211 => 207,
        3131 => 300,
        3151 => 301,
        3180 => 302,
        3230 => 303,
        3310 => 304,
        3350 | 3351 => 305,
        3379 => 306,
        3394 => 307,
        3413 => 308,
        3425 => 309,
        3439 => 310,
        3495 => 311,
        3531 => 312,
        3571 => 313,
        3627 => 314,
        _ => return Err(Error::Invalid),
    })
}

pub(super) fn boundary(key: &str, v: &View<'_>) -> io::Result<Option<u64>> {
    let result = match key {
        "pyc" => parse(v),
        "exe" => legacy::windows(v),
        "prc" => legacy::palm(v),
        _ => return Ok(None),
    };
    match result {
        Ok(n) => Ok((n <= v.len()).then_some(n)),
        Err(Error::Invalid) => Ok(None),
        Err(Error::Read(e)) => Err(e),
    }
}

fn parse(v: &View<'_>) -> Result<u64> {
    let mut header = [0; 8];
    v.read_at(0, &mut header)?;
    require(&header[2..4] == b"\r\n")?;
    let version = version(u16::from_le_bytes([header[0], header[1]]))?;
    let start = match version {
        ..=302 => 8,
        303..=306 => 12,
        _ => {
            // PEP 552 timestamp, unchecked hash or checked hash.
            require(matches!(
                u32::from_le_bytes(header[4..].try_into().unwrap()),
                0 | 1 | 3
            ))?;
            16
        }
    };
    let mut p = Parser {
        input: BufReader::new(v.suffix(start)?),
        pos: start,
        limit: v.len().min(MAX_LENGTH),
        version,
        remaining: MAX_OBJECTS,
        refs: Vec::new(),
        interned: 0,
    };
    let tag = p.byte()?;
    require(tag & 0x7f == b'c')?;
    p.tagged(tag, 0)?;
    Ok(p.pos)
}

struct Parser<'a> {
    input: BufReader<View<'a>>,
    pos: u64,
    limit: u64,
    version: u16,
    remaining: u32,
    refs: Vec<Kind>,
    interned: u32,
}

#[derive(Clone, Copy)]
enum Kind {
    Pending,
    Bytes(u32),
    Text,
    Tuple { len: u32, names: bool },
    Other,
}

impl Parser<'_> {
    fn read<const N: usize>(&mut self) -> Result<[u8; N]> {
        require(N as u64 <= self.limit - self.pos)?;
        let mut b = [0; N];
        self.input.read_exact(&mut b)?;
        self.pos += N as u64;
        Ok(b)
    }

    fn skip(&mut self, n: u64) -> Result<()> {
        require(n <= self.limit - self.pos)?;
        self.input.seek_relative(n as i64)?;
        self.pos += n;
        Ok(())
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.read::<1>()?[0])
    }

    fn count(&mut self) -> Result<u32> {
        let n = i32::from_le_bytes(self.read()?);
        u32::try_from(n).map_err(|_| Error::Invalid)
    }

    fn code_number(&mut self) -> Result<u32> {
        if self.version < 203 {
            Ok(u16::from_le_bytes(self.read()?).into())
        } else {
            self.count()
        }
    }

    fn object(&mut self, depth: u8) -> Result<Kind> {
        let tag = self.byte()?;
        self.tagged(tag, depth)
    }

    fn is_name(&self, kind: Kind) -> bool {
        matches!(kind, Kind::Text) || (self.version < 300 && matches!(kind, Kind::Bytes(_)))
    }

    fn tagged(&mut self, tag: u8, depth: u8) -> Result<Kind> {
        require(depth < MAX_DEPTH && self.remaining > 0)?;
        self.remaining -= 1;
        let ty = tag & 0x7f;
        // Reference indexes are assigned before writing any children.
        // Never follow links recursively or accept incomplete targets.
        let save = tag & 0x80 != 0;
        let index = self.refs.len();
        if save {
            require(self.version >= 304 && ty != b'r')?;
            self.refs.push(Kind::Pending);
        }
        let kind = match ty {
            b'r' if self.version >= 304 => {
                let id = self.count()? as usize;
                let kind = *self.refs.get(id).ok_or(Error::Invalid)?;
                require(!matches!(kind, Kind::Pending))?;
                kind
            }
            b'R' if self.version < 304 => {
                require(self.count()? < self.interned)?;
                Kind::Text
            }
            b's' | b't' | b'u' | b'a' | b'A' | b'z' | b'Z' => {
                let short = matches!(ty, b'z' | b'Z');
                if short || matches!(ty, b'a' | b'A') {
                    require(self.version >= 304)?;
                }
                let len = if short {
                    self.byte()?.into()
                } else {
                    self.count()?
                };
                self.skip(len.into())?;
                if ty == b't' && self.version < 304 {
                    self.interned += 1;
                }
                if ty == b's' || (ty == b't' && self.version < 300) {
                    Kind::Bytes(len)
                } else {
                    Kind::Text
                }
            }
            b'(' | b')' | b'<' | b'>' | b'[' => {
                let len = if ty == b')' {
                    require(self.version >= 304)?;
                    self.byte()?.into()
                } else {
                    self.count()?
                };
                require(len <= self.remaining && u64::from(len) <= self.limit - self.pos)?;
                let mut names = true;
                for _ in 0..len {
                    let item = self.object(depth + 1)?;
                    names &= self.is_name(item);
                }
                if matches!(ty, b'(' | b')') {
                    Kind::Tuple { len, names }
                } else {
                    Kind::Other
                }
            }
            b'{' => {
                loop {
                    let key = self.byte()?;
                    if key == b'0' {
                        break;
                    }
                    self.tagged(key, depth + 1)?;
                    self.object(depth + 1)?;
                }
                Kind::Other
            }
            b':' if self.version >= 314 => {
                for _ in 0..3 {
                    self.object(depth + 1)?;
                }
                Kind::Other
            }
            b'c' => {
                self.code(depth + 1)?;
                Kind::Other
            }
            _ => {
                self.scalar(ty)?;
                Kind::Other
            }
        };
        if save {
            self.refs[index] = kind;
        }
        Ok(kind)
    }

    fn scalar(&mut self, ty: u8) -> Result<()> {
        match ty {
            b'N' | b'S' | b'.' | b'T' | b'F' => Ok(()),
            b'i' => self.skip(4),
            b'I' | b'g' => self.skip(8),
            b'y' => self.skip(16),
            b'l' => {
                let digits = i32::from_le_bytes(self.read()?).unsigned_abs();
                self.skip(u64::from(digits) * 2)
            }
            b'f' | b'x' => {
                for _ in 0..if ty == b'f' { 1 } else { 2 } {
                    let n = self.byte()?;
                    require(n > 0)?;
                    self.skip(n.into())?;
                }
                Ok(())
            }
            _ => Err(Error::Invalid),
        }
    }

    fn bytes(&mut self, depth: u8) -> Result<u32> {
        match self.object(depth)? {
            Kind::Bytes(n) => Ok(n),
            _ => Err(Error::Invalid),
        }
    }
    fn names(&mut self, depth: u8) -> Result<u32> {
        match self.object(depth)? {
            Kind::Tuple { len, names: true } => Ok(len),
            _ => Err(Error::Invalid),
        }
    }

    fn code(&mut self, depth: u8) -> Result<()> {
        let args = self.code_number()?;
        if self.version >= 308 {
            require(self.code_number()? <= args)?; // positional-only
        }
        let keyword = if self.version >= 300 {
            self.code_number()?
        } else {
            0
        };
        let locals = if self.version < 311 {
            Some(self.code_number()?)
        } else {
            None
        };
        self.code_number()?; // stack size
        self.code_number()?; // flags
        let code = self.bytes(depth)?;
        require(code > 0 && (self.version < 306 || code.is_multiple_of(2)))?;
        require(matches!(self.object(depth)?, Kind::Tuple { .. }))?; // constants
        self.names(depth)?;
        let slots = self.names(depth)?;
        require(u64::from(args) + u64::from(keyword) <= u64::from(slots))?;
        if let Some(locals) = locals {
            require(slots == locals)?;
            if self.version >= 201 {
                self.names(depth)?; // free variables
                self.names(depth)?; // cell variables
            }
        } else {
            // 3.11 merged the three name tuples. Each slot has a kind byte.
            require(self.bytes(depth)? == slots)?;
        }
        // Filename, simple name and (since 3.11) qualified name.
        for _ in 0..if self.version >= 311 { 3 } else { 2 } {
            let value = self.object(depth)?;
            require(self.is_name(value))?;
        }
        self.code_number()?; // first line number
        self.bytes(depth)?; // line table
        if self.version >= 311 {
            self.bytes(depth)?; // exception table
        }
        Ok(())
    }
}
