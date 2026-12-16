# Recovery guide

Start with the [build and first recovery](../README.md). Use a stable raw image and a trusted, existing parent directory on a separate drive. Size and modification-time checks can catch some changes during a run. They cannot freeze a live source. If the image changes, discard the results and start again from a stable copy.

## Choose a recovery method

Use `inspect` to find a volume. If you know its byte range, `export` copies it intact as a range, including unused space. To look for individual files without relying on filesystem metadata, use `scan` and `recover`. If a FAT root entry survives, try `deleted` first.

All addresses and sizes below are decimal bytes. Replace the example values with those from your image. A range includes the offset and excludes the byte at offset plus length.

```sh
rescue inspect disk.img --sector-size 512 --deep
rescue export disk.img --offset 1048576 --length 67108864 -o /mnt/recovery/volume.img
rescue scan disk.img --offset 1048576 --length 67108864 --formats pdf,zip
```

Use the original logical sector size for inspection and GPT recovery. Supported sizes are 512 (default), 1024, 2048 and 4096. Deep inspection searches sector boundaries for surviving volume metadata, including FAT, exFAT, NTFS, ext2/3/4 and XFS. Review warnings and overlapping candidates. A filesystem signature alone cannot establish that the volume is usable.

If the primary GPT is invalid and the backup passes validation, reserve room for the entire image and run `rescue repair-gpt disk.img -o /mnt/recovery/rebuilt.img`. Inspect the new copy before using it. This command cannot fix filesystem damage, rebuild a protective MBR or reconcile two valid but conflicting GPTs.

### Deleted FAT root files

```sh
rescue --json deleted disk.img --offset 1048576
rescue undelete disk.img --offset 1048576 --entry 1081376 -o /mnt/recovery/candidate.bin
```

Keep the same volume offset for both commands. Copy the absolute `entry` value from a record with `contiguous_free` set to true. The record's `offset` points to file data. The contiguous range must be free in every active FAT. Reused clusters and fragmentation can still produce unrelated bytes. Compare the exported digest with a trusted original if available.

## Tune carving

`scan` and `recover` take the same selection options. Without a range they examine the entire image, including allocated files. A selected range bounds both discovery and validation.

| Option | Default and effect |
| --- | --- |
| `--formats` | All enabled families. Use comma-separated keys from `rescue formats`. For example, `riff` includes WAV, AVI and WebP, and `zip` includes ZIP-based documents. |
| `--signature-file` | Optional local PhotoRec-style rules. Custom matches use estimated boundaries. |
| `--extended` | Off. Adds signature-only families. In `rescue --json formats --extended`, look for `structured: false`. |
| `--embedded` | Off. Enables hits inside accepted files. Expect duplicates and higher output volume. |
| `--partial` | Off. Retains some candidates where a parser ran out of available bytes. |
| `--threads` | Available CPUs up to 8. Accepts 1–32. Try 1 on storage that slows down under concurrent reads. |
| `--chunk-size` | 2097152 per worker, plus overlap for split signatures. |
| `--max-file-size` | 1073741824 per candidate. Larger files may be missed or appear partial. |
| `--max-files`, `--max-output-bytes` | 100000 files and the maximum unsigned 64-bit byte count. Exceeding either stops the run with an error, including during dry scans. Leave room for metadata and filesystem overhead. |

Workers search overlapping chunks in parallel. The library validates candidates and writes files in source order. Scan buffers including overlap are capped at 256 MiB combined. Hit lists, parsers and other allocations use additional memory. If a chunk exceeds 65,536 signature hits, reduce `--chunk-size` or narrow `--formats`.

Repeated parser reads share a budget of 16 times the selected length plus 64 MiB. A damaged ZIP with many entries or a scan with `--embedded` can trigger repeated checks of the same data. A budget error stops the scan and leaves the results incomplete. Retry without `--embedded`, select only the families you need with `--formats`, or scan smaller ranges with `--offset` and `--length`. Allow overlap for files that cross range boundaries.

### Use a custom signature

A UTF-8 text file can contain lines with an extension, a byte offset in the candidate and an exact byte pattern. Offsets may be decimal or hexadecimal. Join quoted strings, single quoted bytes and hexadecimal byte pairs with commas or whitespace. Lines starting with a hash are comments. For example, save this as `custom.sig` to match the ASCII text `DATAREC` and two following bytes at offset 4.

```text
datrec 4 "DATAREC",0x0102
```

Run `rescue scan disk.img --signature-file custom.sig --formats datrec`. This accepts a subset of the PhotoRec syntax. Use 1–16 ASCII letters or digits for a distinct extension. Structured family names are reserved. Each pattern is limited to 4,095 bytes and must end within the first 65,535 bytes. The file may contain 256 rules and 64 KiB of pattern bytes in at most 512 KiB of text. Short patterns can quickly exceed the hit or output limits.

## Interpret and verify results

The output filename encodes the absolute offset in hexadecimal. Each line of `manifest.jsonl` records the decimal offset, size, extension, integrity, filename, SHA-256 and optional prediction. Read the integrity field separately from the digest.

| Integrity | Evidence |
| --- | --- |
| `checksum` | Format-specific checksums passed, for example PNG chunk CRCs. |
| `structural` | Selected format rules support the boundary. Payloads can still be damaged. |
| `partial` | A structured candidate ended early. The filename includes `.partial`. |
| `estimated` | A signature matched without a structured parser. The filename includes `.estimated`. |

Partial and estimated files stop at the next accepted start (including another partial or estimate), the selected range end or `--max-file-size`, whichever comes first. Estimates also stop at 16 MiB. Rejected signatures leave the boundary unchanged. A false positive can still cut a file short, and an estimate may include unrelated data.

Run `rescue --json verify /mnt/recovery/photos`. Look for `completed: true` and zero `failed` and `extra`. Keep logs outside the recovery folder. Cancellation can leave valid saved files with a cancelled summary, and errors can leave no summary. Preserve these results and retry into a fresh folder. The manifest is unsigned. Protect it independently if tamper detection matters.

## Live reports and automation

```sh
rescue --json recover disk.img --threads 4 --max-output-bytes 8589934592 -o /mnt/recovery/run2
```

Interactive progress goes to stderr in human mode. In JSON mode, scan and recovery emit one object per line on stdout. Each has an `event` and `data`. A `found` event contains a finding, with null filename and hash during dry scans. A `progress` event or final `summary` contains counters including `scanned`, `total`, `files`, `bytes`, `elapsed_ms` and `cancelled`. The range starts at `range_offset`. During copies, `in_flight_bytes` tracks the temporary file separately from committed bytes. A long format check can delay an update. Use `--quiet` to suppress progress.

`deleted` emits one JSON object per entry and can produce no lines. Other JSON commands emit a single value. Check exit status even if stdout contains results. Success returns 0, runtime or verification failure 1, argument parsing failure 2 and cooperative cancellation 130. Use Ctrl-C to request cancellation of a scan or recovery.

## Optional local classifier

Create 2–128 label folders under `samples`, for example `samples/photos` and `samples/reports`. Use 1–48 ASCII letters, digits, underscores or hyphens per label. Place nonempty representative files directly inside each folder. Keep separate examples for evaluation.

```sh
rescue train samples -o /mnt/recovery/model.json
rescue scan disk.img --ai-model /mnt/recovery/model.json
```

Training averages normalized byte histograms from the first 64 KiB of each sample. Prediction reports the closest class by cosine similarity. The score measures resemblance. It is uncalibrated. Even unrelated data gets a nearest label, and compressed formats can look alike. Predictions only annotate findings. They never change file selection, boundaries or integrity. The local model contains labels and class vectors.

## Embed the library

In a sibling project's Cargo.toml, adjust the path to the directory containing Rescue's root Cargo.toml.

```toml
[dependencies]
rescue = { package = "rescue-rs", path = "../rescue", default-features = false }
```

```rust
use rescue::{Cancel, Event, Options, run};
use std::{io, path::Path};

fn main() -> io::Result<()> {
    let options = Options { formats: vec!["png".into()], ..Options::default() };
    let cancel = Cancel::default();
    let stats = run(Path::new("disk.img"), None, &options, &cancel, |event| {
        if let Event::Found(f) = event {
            println!("{} bytes at {}", f.size, f.offset);
        }
    })?;
    println!("{} findings, cancelled={}", stats.files, stats.cancelled);
    Ok(())
}
```

Pass `Some(new_directory.as_path())` for recovery. Callbacks run synchronously on the caller's thread. Clone the cancellation token for another thread and call `cancel()` on the clone. Check `stats.cancelled` even on success. See [the recovery example](../examples/recover.rs) for writing and verification, or run `cargo doc --no-deps --no-default-features` for local API documentation.
