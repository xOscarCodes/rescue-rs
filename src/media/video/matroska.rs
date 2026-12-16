//! EBML levels with unknown sizes end at a sibling, an enclosing element's
//! end or EOF. Never search inside payloads for a marker (RFC 8794 §6.2).
use super::*;

const SEGMENT: u64 = 0x18538067;
const CLUSTER: u64 = 0x1f43b675;
const INFO: u64 = 0x1549a966;
const TRACKS: u64 = 0x1654ae6b;

fn segment_child(id: u64) -> bool {
    matches!(
        id,
        CLUSTER
            | INFO
            | TRACKS
            | 0x114d9b74
            | 0x1c53bb6b
            | 0x1941a469
            | 0x1043a770
            | 0x1254c367
            | 0xec
            | 0xbf
    )
}

fn cluster_child(id: u64) -> bool {
    matches!(
        id,
        0xe7 | 0x5854 | 0xa7 | 0xab | 0xa3 | 0xa0 | 0xaf | 0xec | 0xbf
    )
}

enum Item {
    End,
    Element {
        id: u64,
        start: u64,
        end: Option<u64>,
    },
}
use Item::Element;

struct Parser<'a, 'b> {
    v: &'a View<'b>,
    remaining: usize,
}

impl Parser<'_, '_> {
    // A finite parent is a hard limit. For an open master, inspect the ID
    // before interpreting any size bytes belonging to the next level/file.
    fn element(
        &mut self,
        p: u64,
        parent: Option<u64>,
        accepts: Option<fn(u64) -> bool>,
    ) -> io::Result<Option<Item>> {
        let left = parent.unwrap_or(self.v.len()) - p;
        if left == 0 {
            return Ok(Some(Item::End));
        }
        require!(self.remaining > 0);
        self.remaining -= 1;
        let mut buf = [0; 12];
        let n = left.min(12) as usize;
        self.v.read_at(p, &mut buf[..n])?;
        let width = 1 + buf[0].leading_zeros() as usize;
        if width > 4 || width > n {
            return Ok(accepts.map(|_| Item::End));
        }
        let id = buf[..width]
            .iter()
            .fold(0_u64, |x, &b| (x << 8) | u64::from(b));
        if accepts.is_some_and(|valid| !valid(id)) {
            return Ok(Some(Item::End));
        }
        let size_width = 1 + buf[width].leading_zeros() as usize;
        require!(width == n || size_width <= 8);
        if width + size_width > n {
            if parent.is_none() {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            return Ok(None);
        }
        let mut size = u64::from(buf[width] ^ (0x80 >> (size_width - 1)));
        for &b in &buf[width + 1..width + size_width] {
            size = (size << 8) | u64::from(b);
        }
        let start = p + (width + size_width) as u64;
        let end = if size == (1 << (7 * size_width)) - 1 {
            require!(matches!(id, SEGMENT | CLUSTER));
            None
        } else {
            if let Some(limit) = parent {
                require!(size <= limit - start);
            } else if size > self.v.len() - start {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            Some(start + size)
        };
        Ok(Some(Element { id, start, end }))
    }

    fn block(&self, p: u64, end: u64, simple: bool) -> io::Result<bool> {
        let len = end - p;
        if len < 5 {
            return Ok(false);
        }
        let mut b = [0; 12];
        self.v.read_at(p, &mut b[..len.min(12) as usize])?;
        let width = 1 + b[0].leading_zeros() as usize;
        if width > 8 || len < (width + 4) as u64 {
            return Ok(false);
        }
        // A nonzero track VINT, signed timecode, flags and frame data.
        b[0] ^= 0x80 >> (width - 1);
        let flags = b[width + 2];
        let reserved = if simple { 0x70 } else { 0xf1 };
        if b[..width].iter().all(|&byte| byte == 0) || flags & reserved != 0 {
            return Ok(false);
        }
        // Laced blocks start with the frame count minus one. Fixed lacing
        // needs equal sizes, Xiph and EBML require additional size fields.
        let lace = flags & 6;
        if lace == 0 {
            return Ok(true);
        }
        let frames = u64::from(b[width + 3]) + 1;
        let bytes = len - (width + 4) as u64;
        Ok(frames >= 2
            && if lace == 4 {
                bytes >= frames && bytes.is_multiple_of(frames)
            } else {
                bytes >= frames + frames - 1
            })
    }

    fn block_group(&mut self, mut p: u64, end: u64) -> io::Result<bool> {
        let mut block = false;
        while p < end {
            let Some(Element {
                id,
                start,
                end: Some(next),
            }) = self.element(p, Some(end), None)?
            else {
                return Ok(false);
            };
            if id == 0xa1 {
                if block || !self.block(start, next, false)? {
                    return Ok(false);
                }
                block = true;
            }
            p = next;
        }
        Ok(block)
    }

    fn cluster(
        &mut self,
        mut p: u64,
        end: Option<u64>,
        segment_end: Option<u64>,
    ) -> io::Result<Option<u64>> {
        let mut timestamp = false;
        let mut block = false;
        let filter = if end.is_none() {
            Some(cluster_child as fn(u64) -> bool)
        } else {
            None
        };
        loop {
            match self.element(p, end.or(segment_end), filter)? {
                Some(Item::End) => return Ok((timestamp && block).then_some(p)),
                Some(Element {
                    id,
                    start,
                    end: Some(next),
                }) => {
                    match id {
                        0xe7 => {
                            require!(!timestamp && next - start <= 8);
                            timestamp = true;
                        }
                        0xa3 | 0xa0 => {
                            require!(if id == 0xa3 {
                                self.block(start, next, true)?
                            } else {
                                self.block_group(start, next)?
                            });
                            block = true;
                        }
                        0xbf => require!(next - start == 4),
                        _ => require!(cluster_child(id)),
                    }
                    p = next;
                }
                _ => return Ok(None),
            }
        }
    }
}

pub(super) fn probe(v: &View<'_>) -> Probe {
    let mut parser = Parser {
        v,
        remaining: 1_000_000,
    };
    let Some(Element {
        id: 0x1a45dfa3,
        start: mut p,
        end: Some(header_end),
    }) = parser.element(0, None, None)?
    else {
        return Ok(None);
    };
    require!(header_end <= 65536);
    let mut ext = None;
    while p < header_end {
        let Some(Element {
            id,
            start,
            end: Some(next),
        }) = parser.element(p, Some(header_end), None)?
        else {
            return Ok(None);
        };
        if id == 0x4282 {
            require!(ext.is_none());
            ext = match next - start {
                4 if &read::<4>(v, start)? == b"webm" => Some("webm"),
                8 if &read::<8>(v, start)? == b"matroska" => Some("mkv"),
                _ => return Ok(None),
            };
        }
        p = next;
    }
    let Some(ext) = ext else { return Ok(None) };
    let Some(Element {
        id: SEGMENT,
        start,
        end,
    }) = parser.element(p, None, None)?
    else {
        return Ok(None);
    };
    p = start;
    let (mut info, mut tracks, mut cluster) = (false, false, false);
    let filter = if end.is_none() {
        Some(segment_child as fn(u64) -> bool)
    } else {
        None
    };
    loop {
        match parser.element(p, end, filter)? {
            Some(Item::End) => {
                require!(info && tracks && cluster);
                return found(v, ext, p);
            }
            Some(Element {
                id: CLUSTER,
                start,
                end: limit,
            }) if limit.is_none() || end.is_none() => {
                let Some(next) = parser.cluster(start, limit, end)? else {
                    return Ok(None);
                };
                p = next;
                cluster = true;
            }
            Some(Element {
                id,
                start,
                end: Some(next),
            }) => {
                match id {
                    INFO => info = next > start,
                    TRACKS => tracks = next > start,
                    CLUSTER => cluster = next > start,
                    0xbf => require!(next - start == 4),
                    0x1a45dfa3 | SEGMENT => return Ok(None),
                    _ => {}
                }
                p = next;
            }
            _ => return Ok(None),
        }
    }
}
