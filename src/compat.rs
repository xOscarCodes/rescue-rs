//! Permissive carving checks for a limited set of built-in registrations.
//! Ported from TestDisk file_{che,exr,fbx,fds,flac,lz,lzo,nes,ogg,pcap,plist,
//! tar,txt,vault}.c, filegen.c and utfsize.c (GPL-2.0-or-later, see NOTICE).
//! The regular compatibility reader runs after the structured reader declines
//! a hit. PhotoRec's explicit paranoid_no mode has separate block readers.
pub(crate) mod paranoid_no;
mod permissive;
use crate::{Extent, Integrity, Signature, View};
use std::io;

const LIMIT: u64 = 16 << 20;
const CHUNK: usize = 64 << 10;
// Model PhotoRec's 512-byte data checks independently of the scanner's I/O size.
const BLOCK: usize = 512;
const XML: &[u8] = b"\xff\xfe<\0?\0x\0m\0l\0 \0v\0e\0r\0s\0i\0o\0n\0=\0";

// Keep small, consecutive record lookups in memory. Refill through the
// original View so cancellation, read budgets and range limits still apply.
struct Reader<'a> {
    view: &'a View<'a>,
    len: usize,
    start: usize,
    buf: Vec<u8>,
}

impl<'a> Reader<'a> {
    fn new(view: &'a View<'a>) -> Self {
        Self {
            view,
            len: view.len().min(LIMIT) as usize,
            start: 0,
            buf: Vec::new(),
        }
    }

    fn bytes(&mut self, at: usize, count: usize) -> io::Result<&[u8]> {
        debug_assert!(count <= CHUNK && at + count <= self.len);
        if at < self.start || at + count > self.start + self.buf.len() {
            // Most short records end in the first sector.
            let n = if self.buf.is_empty() {
                count
            } else {
                CHUNK.min(self.len - at)
            };
            self.buf.resize(n, 0);
            self.view.read_at(at as u64, &mut self.buf)?;
            self.start = at;
        }
        let i = at - self.start;
        Ok(&self.buf[i..i + count])
    }

    fn che(&mut self) -> io::Result<usize> {
        let mut pos = 25;
        while pos + 28 <= self.len {
            let h = self.bytes(pos, 28)?;
            let size = u32::from_le_bytes(h[16..20].try_into().unwrap()) as usize;
            let last = h.starts_with(b"ConnectionInfo");
            if size > self.len - pos - 28 {
                // Never manufacture missing bytes of a terminal record.
                return Ok(if last { self.len } else { pos });
            }
            if last {
                return Ok(pos + 28 + size);
            }
            if size == 0 {
                break;
            }
            pos += 28 + size;
        }
        Ok(pos)
    }

    fn fbx(&mut self) -> io::Result<usize> {
        // file_search_footer searches the entire 4 KiB page containing
        // len - extra - 1. Keep only actual source bytes, even if the C
        // callback's ftruncate would extend the output with zeroes.
        const EXTRA: usize = 237;
        const FOOTER: [u8; 11] = [0; 11];
        if self.len <= EXTRA {
            return Ok(self.len);
        }
        let mut end = self.len.min((self.len - EXTRA).next_multiple_of(4096));
        while end >= FOOTER.len() {
            let start = end.saturating_sub(CHUNK);
            let page = self.bytes(start, end - start)?;
            if let Some(i) = memchr::memmem::rfind(page, &FOOTER) {
                return Ok(self.len.min(start + i + FOOTER.len() + EXTRA));
            }
            if start == 0 {
                break;
            }
            end = start + FOOTER.len() - 1;
        }
        Ok(0)
    }

    fn flac(&mut self) -> io::Result<usize> {
        // No file_check_size. An unterminated metadata chain may survive,
        // but a reserved block type triggers DC_ERROR.
        let mut pos = 4;
        let end = self.len.next_multiple_of(BLOCK);
        while pos < self.len && pos + 4 < end {
            let h = self.bytes(pos, 4.min(self.len - pos))?;
            if h[0] & 0x7f == 0x7f {
                return Ok(0);
            }
            let Some(&[kind, a, b, c]) = h.first_chunk::<4>() else {
                break;
            };
            let size = u32::from_be_bytes([0, a, b, c]) as usize;
            if pos == 4 && self.len < 4 + size {
                return Ok(0);
            }
            if kind & 0x80 != 0 {
                break;
            }
            pos += 4 + size;
        }
        Ok(self.len)
    }

    fn ogg(&mut self) -> io::Result<usize> {
        // Upstream waits for more than a full segment table of lookahead
        // before inspecting a new page. file_check_size rejects overrun.
        let mut pos = 0;
        let end = self.len.next_multiple_of(BLOCK);
        while pos < self.len && pos + 282 < end {
            let h = self.bytes(pos, 282.min(self.len - pos))?;
            if !h.starts_with(b"OggS\0") {
                break;
            }
            let Some(&count) = h.get(26) else {
                return Ok(0);
            };
            let Some(table) = h.get(27..27 + count as usize) else {
                return Ok(0);
            };
            pos += 27 + table.len() + table.iter().map(|&n| n as usize).sum::<usize>();
        }
        Ok(pos)
    }

    fn vault(&mut self) -> io::Result<usize> {
        let mut pos = 18;
        while pos + 29 <= self.len {
            let b = self.bytes(pos, CHUNK.min(self.len - pos))?;
            for i in memchr::memchr_iter(b'-', &b[..b.len() - 28]) {
                if b[i + 5] == b'-' && b[i + 10] == b'-' && b[i + 15] == b'-' && b[i + 28] == 0 {
                    return Ok(pos + i + 29);
                }
            }
            pos += b.len() - 28;
        }
        // Without a terminator the calculated length follows each block.
        Ok(self.len)
    }

    fn text(&mut self, html: bool) -> io::Result<usize> {
        const TAG: &[u8] = b"</html>";
        for pos in (0..self.len).step_by(BLOCK) {
            let start = pos.saturating_sub(TAG.len());
            let end = self.len.min(pos + BLOCK);
            let b = self.bytes(start, end - start)?;
            // data_check_html looks for the tag before checking UTFsize.
            // A tag ending exactly at a block edge waits for the next block.
            if html
                && let Some(i) = memchr::memchr_iter(b'<', b).find(|&i| {
                    b.get(i..i + TAG.len())
                        .is_some_and(|s| s.eq_ignore_ascii_case(TAG))
                })
            {
                let at = i + TAG.len();
                if start + at < pos + BLOCK {
                    let newline = b[at..]
                        .iter()
                        .take_while(|&&c| matches!(c, b'\r' | b'\n'))
                        .count();
                    return Ok(start + at + newline);
                }
            }
            // UTFsize's optional multibyte sequences skip only continuation
            // bytes, which are also individually accepted by its byte test.
            if let Some(i) = b[pos - start..].iter().position(
                |c| matches!(c, 0..=7 | 11 | 12 | 16..=31 | 127 | 0xc0 | 0xc1 | 0xf7 | 0xfd..=0xff),
            ) {
                return Ok(if i < 10 { pos } else { pos + i });
            }
        }
        Ok(self.len)
    }
}

pub(crate) fn tar_header(h: &[u8]) -> bool {
    h.len() >= 512
        && (h[154] == 0 || h[155] == b' ')
        && (&h[257..263] == b"ustar\0" || &h[257..265] == b"ustar  \0")
}

pub(crate) fn probe(sig: &Signature, v: &View<'_>) -> io::Result<Option<Extent>> {
    let key = sig.key.as_str();
    if sig.structured && permissive::handles(key) {
        return permissive::probe(sig, v);
    }
    if !sig.structured
        || sig.offset != (if key == "tar" { 257 } else { 0 })
        || !matches!(
            key,
            "che"
                | "exr"
                | "fbx"
                | "fds"
                | "flac"
                | "lz"
                | "lzo"
                | "nes"
                | "ogg"
                | "pcap"
                | "plist"
                | "tar"
                | "fasttxt"
                | "vault"
        )
    {
        return Ok(None);
    }
    let mut r = Reader::new(v);
    let len = r.len;
    let h = r.bytes(0, len.min(BLOCK))?;
    if !h
        .get(sig.offset..)
        .is_some_and(|b| b.starts_with(&sig.magic))
    {
        return Ok(None);
    }
    // Several Rust triggers are shorter or more specific than PhotoRec's.
    // Require both the scanner's trigger and the full upstream registration.
    let (extension, size) = match (key, sig.magic.as_slice()) {
        ("che", b"Compucon EOS Design File") => (key, r.che()?),
        ("exr", b"v/1\x01" | b"v/1\x01\x02") if len >= 32 && h[4] == 2 => (key, len),
        ("fbx", b"Kaydara FBX Binary  ") => (key, r.fbx()?),
        ("fds", b"FDS\x1a") if len >= 16 => (key, 16 + h[4] as usize * 65500),
        ("nes", b"NES\x1a") if len >= 16 => {
            (key, 16 + h[4] as usize * 16384 + h[5] as usize * 8192)
        }
        ("flac", b"fLaC" | b"fLaC\0" | b"fLaC\x80") if len >= 8 && matches!(h[4], 0 | 0x80) => {
            (key, r.flac()?)
        }
        ("ogg", b"OggS\0" | b"OggS\0\x02" | b"OggS\0\x06") => {
            let video =
                h.get(28..35) == Some(b"\x80theora") || h.get(120..127) == Some(b"\x80theora");
            (if video { "ogv" } else { "ogg" }, r.ogg()?)
        }
        ("lz", b"LZIP\x01")
        | ("lzo", b"\x89LZO\0\r\n\x1a\n")
        | ("pcap", b"\xd4\xc3\xb2\xa1\x01\0" | b"\xd4\xc3\xb2\xa1\x02\0")
        | ("plist", b"bplist00") => (key, len),
        // file_tar.c's digit tests use || and accept every byte. The
        // terminator check remains. This does not validate the checksum.
        ("tar", b"ustar" | b"ustar\0" | b"ustar  \0") if tar_header(h) => (key, len),
        ("fasttxt", b"\n<!DOCTYPE html" | b"<!DOCTYPE html" | b"<!DOCTYPE HTML")
            if len >= 15 && h[14] != 0 =>
        {
            ("html", r.text(true)?)
        }
        ("fasttxt", b"@<TRIPOS>MOLECULE") => ("mol2", r.text(false)?),
        ("fasttxt", XML) => ("xml", len),
        ("fasttxt", magic) => return permissive::text(magic, &mut r),
        ("vault", b"SafeBootEncVol1\0\x01\x01") => (key, r.vault()?),
        _ => return Ok(None),
    };
    Ok((1..=len).contains(&size).then(|| Extent {
        extension: extension.into(),
        size: size as u64,
        integrity: Integrity::Estimated,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cancel, Options, catalog};
    use std::{fs, io::Write, path::Path, process::Command, sync::atomic::AtomicU64};

    struct Case {
        sig: Signature,
        bytes: Vec<u8>,
        expected: Option<(&'static str, usize)>,
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    fn cases() -> Vec<Case> {
        let inventory: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("signatures.json")).unwrap();
        let mut cases = Vec::new();
        let mut add = |id: usize, mut bytes: Vec<u8>, ext, size| {
            let rule = &inventory[id];
            let sig = Signature {
                key: rule["key"].as_str().unwrap().into(),
                offset: rule["offset"].as_u64().unwrap() as usize,
                magic: hex(rule["hex"].as_str().unwrap()),
                structured: true,
            };
            bytes[sig.offset..sig.offset + sig.magic.len()].copy_from_slice(&sig.magic);
            cases.push(Case {
                sig,
                bytes,
                expected: (size != 0).then_some((ext, size)),
            });
        };

        // Place each registration before a PNG at three different distances.
        // Vary the run of zeroes to move the FBX footer across a read boundary.
        for n in [1024, 4608, 2 * CHUNK + 512] {
            for (id, ext, size) in [
                (56, "che", 25),
                (132, "exr", n),
                (144, "fds", 16),
                (150, "flac", n),
                (151, "flac", n),
                (256, "lz", n),
                (268, "lzo", n),
                (331, "nes", 16),
                (336, "ogg", 27),
                (344, "pcap", n),
                (345, "pcap", n),
                (355, "plist", n),
                (453, "tar", n),
                (454, "tar", n),
                (538, "html", 15),
                (557, "xml", n),
                (562, "mol2", 17),
                (733, "vault", n),
            ] {
                add(id, vec![0; n], ext, size);
            }
            let mut b = vec![1; n];
            let end = if n > CHUNK { n - CHUNK + 5 } else { n / 2 };
            b[end - 11..end].fill(0);
            add(140, b, "fbx", end + 237);
        }
        let mut b = vec![0; 512];
        b[41..45].copy_from_slice(&101u32.to_le_bytes());
        let next = 25 + 28 + 101;
        b[next..next + 14].copy_from_slice(b"ConnectionInfo");
        b[next + 16] = 9;
        add(56, b, "che", next + 28 + 9);
        let mut b = vec![0; CHUNK];
        b[4] = 1;
        add(144, b, "fds", 65516);
        let mut b = vec![0; 16896];
        b[5] = 2;
        add(331, b, "nes", 16400);

        let mut b = vec![0; CHUNK + 1024];
        // Start the next four-byte header two bytes before the end of
        // the second read (512 + CHUNK).
        let at = 512 + CHUNK - 2;
        b[5..8].copy_from_slice(&((at - 8) as u32).to_be_bytes()[1..]);
        b[at] = 0x7f;
        add(150, b.clone(), "flac", 0);
        b[at] = 0x80;
        add(150, b, "flac", CHUNK + 1024);
        let mut b = vec![0; 512];
        b[6..8].copy_from_slice(&508u16.to_be_bytes());
        add(151, b, "flac", 512);
        for first in [229, 230] {
            for n in [512, 1024] {
                let mut b = vec![0; n];
                b[26] = 1;
                b[27] = (first - 28) as u8;
                b[first..first + 5].copy_from_slice(b"OggS\0");
                add(
                    336,
                    b,
                    "ogg",
                    if first + 282 < n { first + 27 } else { first },
                );
            }
        }
        for (at, flags) in [(28, 2), (120, 6)] {
            let mut b = vec![0; 512];
            b[5] = flags;
            b[26] = 1;
            b[27] = 100;
            b[at..at + 7].copy_from_slice(b"\x80theora");
            add(336, b, "ogv", 128);
        }
        let mut b = vec![0; 1024];
        b[148..156].copy_from_slice(b"invalid!");
        add(453, b.clone(), "tar", 0);
        b[155] = b' ';
        add(454, b, "tar", 1024);
        let mut b = vec![b' '; 1024];
        b[510..519].copy_from_slice(b"</hTmL>\r\n");
        add(539, b, "html", 519);
        add(540, vec![0; 512], "html", 0);
        for i in [9, 10] {
            let mut b = vec![b'x'; 1024];
            b[512 + i] = 0xc1;
            add(562, b, "mol2", if i < 10 { 512 } else { 512 + i });
        }
        let mut b = vec![1; CHUNK + 512];
        // Span a sector boundary and the first 64 KiB vault read at byte 18.
        let at = CHUNK - 6;
        b[at..at + 29].copy_from_slice(b"-0123-4567-8901-123456789abc\0");
        add(733, b, "vault", at + 29);
        assert_eq!(cases.len(), 76);
        cases
    }

    fn exercise(reference: Option<&Path>) -> io::Result<()> {
        let sigs = catalog::signatures(&Options {
            extended: true,
            ..Options::default()
        })?;
        let cancel = Cancel::default();
        for (i, case) in cases().into_iter().enumerate() {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("probe");
            fs::write(&path, &case.bytes)?;
            let file = fs::File::open(&path)?;
            let view = View::new(&file, 0, case.bytes.len() as u64, &cancel)?;
            let sig = &case.sig;
            // Also exercise the shorter/longer aliases in the Rust scanner.
            for s in std::iter::once(sig).chain(sigs.iter().filter(|s| {
                s.key == sig.key
                    && s.magic != sig.magic
                    && case.bytes[s.offset..].starts_with(&s.magic)
            })) {
                let hit = probe(s, &view)?;
                if let Some(e) = &hit {
                    assert_eq!(e.integrity, Integrity::Estimated);
                }
                assert_eq!(
                    hit.as_ref()
                        .map(|e| (e.extension.as_str(), e.size as usize)),
                    case.expected,
                    "case {i} {s:?}"
                );
            }
            if let Some(exe) = reference {
                compare(exe, dir.path(), &case).unwrap_or_else(|e| panic!("case {i} {sig:?}: {e}"));
            }
        }
        Ok(())
    }

    // Check actual files, including both control PNGs. Like the full inventory
    // harness, enable only the relevant family and PNG with 512-byte alignment.
    fn compare(exe: &Path, dir: &Path, case: &Case) -> io::Result<()> {
        let png = hex(concat!(
            "89504e470d0a1a0a0000000d4948445200000001000000010802000000907753de",
            "0000000c49444154789c63f8ffff3f0005fe02fe0def46b80000000049454e44ae426082"
        ));
        let end = 4096 + case.bytes.len();
        let mut image = vec![0; end + 65536];
        image[512..512 + png.len()].copy_from_slice(&png);
        image[4096..end].copy_from_slice(&case.bytes);
        image[end..end + png.len()].copy_from_slice(&png);
        fs::write(dir.join("input.dd"), &image)?;
        let hint = if case.sig.key == "fasttxt" {
            "tx?"
        } else {
            &case.sig.key
        };
        let script = format!(
            "partition_none,fileopt,everything,disable,{hint},enable,png,enable,blocksize,512,wholespace,search"
        );
        let out = Command::new(exe)
            .current_dir(dir)
            .env("HOME", dir)
            .env("TERM", "xterm")
            .env("LC_ALL", "C")
            .args(["/d", "c", "/cmd", "input.dd", &script])
            .output()?;
        assert!(out.status.success(), "{out:?}");
        assert!(fs::read(dir.join("input.dd"))? == image);
        let mut expected = vec![("png", png.as_slice()), ("png", png.as_slice())];
        if let Some((ext, len)) = case.expected {
            expected.push((ext, &case.bytes[..len]));
        }
        for file in fs::read_dir(dir.join("c.1"))? {
            let path = file?.path();
            if path.ends_with("report.xml") {
                continue;
            }
            let ext = path.extension().unwrap().to_str().unwrap();
            let data = fs::read(&path)?;
            let Some(idx) = expected
                .iter()
                .position(|&(name, want)| name == ext && data == want)
            else {
                return Err(io::Error::other(format!(
                    "unexpected {ext} of {} bytes, expected {:?}",
                    data.len(),
                    case.expected
                )));
            };
            expected.swap_remove(idx);
        }
        if !expected.is_empty() {
            return Err(io::Error::other(format!(
                "missing output for {:?}",
                case.expected
            )));
        }
        Ok(())
    }

    #[test]
    fn registrations_and_boundaries() -> io::Result<()> {
        exercise(None)
    }

    #[test]
    #[ignore = "requires pinned PhotoRec in REFERENCE_BIN"]
    fn compare_with_photorec() -> io::Result<()> {
        let dir =
            std::env::var_os("REFERENCE_BIN").expect("set REFERENCE_BIN to TestDisk build/src");
        exercise(Some(&Path::new(&dir).join("photorec").canonicalize()?))
    }

    #[test]
    fn require_registered_magic_and_complete_lengths() -> io::Result<()> {
        let cancel = Cancel::default();
        for case in cases().into_iter().take(19) {
            let mut sig = case.sig;
            let mut b = case.bytes;
            let mut file = tempfile::tempfile()?;
            file.write_all(&b)?;
            let view = View::new(&file, 0, b.len() as u64, &cancel)?;
            assert!(probe(&sig, &view)?.is_some());
            for len in 0..sig.offset + sig.magic.len() {
                let short = View::new(&file, 0, len as u64, &cancel)?;
                assert!(probe(&sig, &short)?.is_none());
            }
            let mut wrong_key = sig.clone();
            wrong_key.key = if sig.key == "lz" { "lzo" } else { "lz" }.into();
            assert!(probe(&wrong_key, &view)?.is_none());
            sig.structured = false;
            assert!(probe(&sig, &view)?.is_none());
            sig.structured = true;
            sig.offset += 1;
            assert!(probe(&sig, &view)?.is_none());
            sig.offset -= 1;
            let mut short = sig.clone();
            short.magic.truncate(1);
            assert!(probe(&short, &view)?.is_none());
            // Confirm the original signature even if the native trigger
            // does not cover the last byte.
            if matches!(sig.key.as_str(), "exr" | "flac" | "tar") {
                b[sig.offset + sig.magic.len() - 1] = 0x55;
                sig.magic.truncate(if sig.key == "tar" { 5 } else { 4 });
            } else {
                b[sig.offset] ^= 0x80;
            }
            let mut corrupt = tempfile::tempfile()?;
            corrupt.write_all(&b)?;
            assert!(probe(&sig, &View::new(&corrupt, 0, b.len() as u64, &cancel)?)?.is_none());
        }
        Ok(())
    }

    #[test]
    fn bounded_reads_and_truncation() -> io::Result<()> {
        let cancel = Cancel::default();
        let mut file = tempfile::tempfile()?;
        let mut sig = Signature {
            key: "vault".into(),
            magic: b"SafeBootEncVol1\0\x01\x01".to_vec(),
            offset: 0,
            structured: true,
        };
        file.write_all(&sig.magic)?;
        file.set_len(LIMIT + 512)?;
        let view = View::new(&file, 0, LIMIT + 512, &cancel)?;
        let budget = AtomicU64::new(512);
        assert!(probe(&sig, &view.clone().with_probe_budget(&budget)).is_err());
        assert_eq!(probe(&sig, &view)?.unwrap().size, LIMIT);
        cancel.cancel();
        assert!(probe(&sig, &view).is_err());

        let cancel = Cancel::default();
        for (key, magic, extra, len) in [
            (
                "che",
                b"Compucon EOS Design File".as_slice(),
                b"".as_slice(),
                24,
            ),
            ("exr", b"v/1\x01", b"\x02", 31),
            ("fds", b"FDS\x1a", b"\x01", 65515),
            ("nes", b"NES\x1a", b"\x01\x01", 24591),
            ("flac", b"fLaC", b"\x80\0\x01\xfd", 512),
            ("ogg", b"OggS\0", b"", 26),
            ("fbx", b"Kaydara FBX Binary  ", b"", 4608),
        ] {
            sig.key = key.into();
            sig.magic = magic.into();
            let mut bytes = [magic, extra].concat();
            bytes.resize(len, 1);
            let mut file = tempfile::tempfile()?;
            file.write_all(&bytes)?;
            let view = View::new(&file, 0, len as u64, &cancel)?;
            assert!(probe(&sig, &view)?.is_none(), "{key}");
        }
        Ok(())
    }
}
