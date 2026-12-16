//! End-to-end recovery benchmark. Run in release mode, with TMPDIR on the target filesystem.
//! Every sample is a fresh process. Throughput includes recovery and verify, excludes fixture checks.
#![forbid(unsafe_code)]

use flate2::{Compression, write::ZlibEncoder};
use rescue::{Cancel, Finding, Integrity, Options};
use std::{
    env,
    fs::{self, File},
    io::{self, Seek, SeekFrom, Write},
    path::Path,
    process::Command,
    time::Instant,
};

const MIB: usize = 1 << 20;
const IMAGE_MIB: usize = 256;
const STRIDE: usize = 8 * MIB;
const SAMPLES: usize = 5;
const CASES: [(&str, usize); 2] = [("sparse", 0), ("noise", IMAGE_MIB * MIB / STRIDE)];

fn noise(state: &mut u64, bytes: &mut [u8]) {
    for block in bytes.as_chunks_mut::<8>().0 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        block.copy_from_slice(&state.to_le_bytes());
    }
}

fn png(index: usize) -> io::Result<Vec<u8>> {
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend(kind);
        out.extend(data);
        out.extend(crc32fast::hash(&out[start..]).to_be_bytes());
    }
    let mut state = 1 + index as u64;
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::none());
    let mut row = [0; 513];
    for _ in 0..512 {
        noise(&mut state, &mut row[1..]);
        encoder.write_all(&row)?;
    }
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    // 512 by 512, grayscale, 8 bits per pixel, non-interlaced.
    chunk(
        &mut bytes,
        b"IHDR",
        &[0, 0, 2, 0, 0, 0, 2, 0, 8, 0, 0, 0, 0],
    );
    chunk(&mut bytes, b"IDAT", &encoder.finish()?);
    chunk(&mut bytes, b"IEND", &[]);
    Ok(bytes)
}

fn offset(index: usize) -> u64 {
    // The signature straddles a default 2 MiB chunk boundary.
    (index * STRIDE + 2 * MIB - 3) as u64
}

fn fixture(image: &Path, files: usize) -> io::Result<()> {
    let mut disk = File::create_new(image)?;
    disk.set_len((IMAGE_MIB * MIB) as u64)?;
    if files > 0 {
        let mut state = 0x1a2b_3c4d_5e6f_7788;
        let mut buf = vec![0; MIB];
        for _ in 0..IMAGE_MIB {
            noise(&mut state, &mut buf);
            disk.write_all(&buf)?;
        }
        for i in 0..files {
            disk.seek(SeekFrom::Start(offset(i)))?;
            disk.write_all(&png(i)?)?;
        }
    }
    disk.sync_all()
}

fn sample(image: &Path, threads: usize, files: usize) -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let out = temp.path().join("recovered");
    let opts = Options {
        threads,
        ..Options::default()
    };
    let start = Instant::now();
    let stats = rescue::run(image, Some(&out), &opts, &Cancel::default(), |_| {})?;
    let recovery = start.elapsed();
    let verify = rescue::verify(&out)?;
    let total = start.elapsed();
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let peak_kib = status
        .lines()
        .find_map(|s| s.strip_prefix("VmHWM:"))
        .and_then(|s| s.split_whitespace().next())
        .unwrap_or("n/a");

    assert!(verify.ok() && !stats.cancelled);
    assert_eq!(stats.scanned, (IMAGE_MIB * MIB) as u64);
    assert_eq!(verify.checked, files as u64);
    let manifest = fs::read_to_string(out.join("manifest.jsonl"))?;
    assert_eq!(manifest.lines().count(), files);
    for (i, line) in manifest.lines().enumerate() {
        let f: Finding = serde_json::from_str(line)?;
        assert_eq!(f.offset, offset(i));
        assert_eq!(f.integrity, Integrity::Checksum);
        assert_eq!(f.extension, "png");
        assert_eq!(fs::read(out.join(f.filename.unwrap()))?, png(i)?);
    }
    println!(
        "{threads},{files},{},{},{:.3},{:.3},{:.2},{peak_kib}",
        stats.candidates,
        stats.bytes,
        recovery.as_secs_f64() * 1000.0,
        (total - recovery).as_secs_f64() * 1000.0,
        IMAGE_MIB as f64 / total.as_secs_f64()
    );
    Ok(())
}

fn main() -> io::Result<()> {
    let args = env::args_os().collect::<Vec<_>>();
    if let [_, flag, label, workers] = args.as_slice()
        && flag == "--sample"
        && let Some(&(_, files)) = CASES.iter().find(|(name, _)| label == name)
        && let Some(threads @ (1 | 4)) = workers.to_str().and_then(|s| s.parse().ok())
    {
        return sample(Path::new(label), threads, files);
    }
    if args.len() != 1 {
        return Err(io::Error::other("run without arguments"));
    }
    let temp = tempfile::tempdir()?;
    println!(
        "image,sample,workers,files,candidates,bytes,recover_ms,verify_ms,total_MiB_s,peak_KiB"
    );
    for (label, files) in CASES {
        let image = temp.path().join(label);
        fixture(&image, files)?;
        for run in 0..=SAMPLES {
            // Warm the page cache with run zero, then alternate execution order.
            for workers in if run % 2 == 0 { [1, 4] } else { [4, 1] } {
                let output = Command::new(env::current_exe()?)
                    .current_dir(temp.path())
                    .arg("--sample")
                    .arg(label)
                    .arg(workers.to_string())
                    .output()?;
                if !output.status.success() {
                    return Err(io::Error::other(
                        String::from_utf8_lossy(&output.stderr).to_string(),
                    ));
                }
                if run != 0 {
                    print!("{label},{run},{}", String::from_utf8_lossy(&output.stdout));
                }
            }
        }
    }
    Ok(())
}
