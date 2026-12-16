# Validation and coverage

Rescue 0.1.0 targets regular raw images. The tests used fresh, synthetic inputs on x86-64 Debian Linux. No physical storage device, real damaged drive, Windows or macOS build was tested. Check important findings against independent records before relying on them.

## Reproduce the checks

Use current stable Rust. The optional desktop requires the [desktop dependencies and frontend build](../desktop/README.md). The [fuzz instructions](../fuzz/README.md) use nightly Rust and cargo-fuzz separately.

```sh
cargo fmt --check
cargo test --locked --all-targets
cargo test --locked --no-default-features
cargo clippy --locked --all-targets -- -D warnings
cargo run --locked --release --no-default-features --example benchmark > runs.csv
(cd desktop && npm ci && npm run build)
cargo test --locked --manifest-path desktop/Cargo.toml
```

The suite covers byte-exact extraction, signatures and footers across chunk boundaries, one and multiple workers, a sparse range crossing 4 GiB, partial and embedded files, CRC failures, output limits, cancellation, collisions and changed source metadata. It exercises missing or extra files, changed digests, invalid records, ordering and local model classification. Disk tests include EBR cycles, lost volume candidates, 512 and 4096 byte sectors, validation of both GPT CRCs, repair into a separate file, exact volume export and FAT12 undelete. The FAT16 and FAT32 paths need independent real-volume validation.

The deterministic robustness suite includes 230 mutated header cases and 96 synthetic disk metadata cases. An AddressSanitizer-enabled libFuzzer smoke run on the integrated Rust code completed 12,000 executions with 4 KiB maximum input length, seed 326493 and the included dictionary. No crash, timeout or invariant failure occurred. This small test cannot establish exhaustive safety or validate all file variants.

The Tauri app ran on a virtual Linux display at [1100 × 760](desktop.png) and [800 × 600](desktop-small.png). The automated native workflow selected an image and destination through the file pickers, started recovery and verified the saved files. The check used an isolated GTK/WebKit installation with a relocated helper path. Install your platform's normal Tauri runtime libraries to run the desktop binary.

## Comparison on a known image

A 16 MiB zero-filled image contained 13 generated samples starting at successive 1 MiB boundaries. The reference program was Debian PhotoRec 7.2 with whole-image search. The upstream checkout used for code analysis and catalogue generation is pinned separately in [NOTICE](../NOTICE). Results compare original file bytes with SHA-256 independently of each tool's own validation.

| Sample | Original bytes | Rust bytes | PhotoRec 7.2 bytes |
|---|---:|---:|---:|
| BMP | 41,526 | 41,526 | 41,526 |
| GIF | 686 | 686 | 686 |
| gzip | 298 | 298 | 1,048,576 |
| JPEG | 1,911 | 1,911 | 1,911 |
| MP4 | 3,153 | 3,153 | 3,153 |
| PDF | 2,792 | 2,792 | 2,792 |
| PNG | 1,039 | 1,039 | 1,039 |
| SQLite | 8,192 | 8,192 | 8,192 |
| TAR | 10,240 | 2,560 | 1,048,576 |
| TIFF | 41,612 | 41,612 | 1,048,576 |
| WAV | 12,844 | 12,844 | 12,844 |
| WebP | 988 | 988 | 988 |
| ZIP | 166 | 166 | 166 |

Both tools located all 13. Rescue matched 12 original hashes and PhotoRec matched 10. Each length match in the table was also a hash match. The Rust TAR output ended after two zero blocks, preserving the archived member and omitting optional record padding. The longer reference outputs included zero-filled space up to the next header. The same Rust engine found six additional contiguous AIFF, AU, ICO, Ogg, PSD and TIFF samples with the expected lengths. These are examples of boundary behavior on specific inputs. They do not estimate real-media recovery rates.

## Throughput

The [benchmark](../examples/benchmark.rs) measures the entire library recovery and verification cycle. It includes parsing, hashing, output synchronization and verification. It excludes generation of test data and separate byte comparisons. Each configuration has one warmup and five timed runs in individual processes, alternating worker counts. Inputs are 256 MiB each. The noise image contains 32 distinct PNGs beginning three bytes before a 2 MiB chunk boundary. Every trial checked the expected file count, offsets, integrity status and bytes.

Measurements used Rust 1.100.1 on a four-CPU shared Linux environment with 16 GiB RAM and OverlayFS. See [raw trials](benchmark.csv). The benchmarked library revision was b9d9898. Later changes included stricter parsing, custom signatures and additional progress reporting.

| Input | Workers | Median MiB/s | Peak resident KiB |
|---|---:|---:|---:|
| Sparse zeros | 1 | 527.55 | 4,088 |
| Sparse zeros | 4 | 1,883.07 | 10,224 |
| Noise and 32 PNGs | 1 | 526.50 | 4,216 |
| Noise and 32 PNGs | 4 | 900.68 | 10,560 |

Both inputs fit in the page cache. Sparse zero blocks can be especially fast. Physical disks, other workloads and the selected formats can change throughput substantially. These figures exclude optional classification and the extended signature search.

## Format boundaries

The default catalogue has 21 structured families. Names are filter keys. The saved extension can differ within a family, such as WebP under RIFF or DOCX under ZIP. Additional discovery rules bring the total to 218 family keys. They use conservative length and diversity filters on upstream signatures, with no claim of equivalent callback logic. Estimated files can contain unrelated bytes.

- JPEG, GIF, BMP, TIFF, ICO, QOI, PSD and PNG use format-aware checks. PNG includes chunk checksums. TIFF supports classic strip and tile layouts. PSD handles raw and run-length encoded composites.
- MP4, RIFF, AIFF, AU, MIDI and Ogg use selected container structures. Single-stream Ogg includes page CRCs. MP4 boxes whose length depends on the enclosing file's end cannot be trusted in raw disk space.
- ZIP, gzip, 7z, CAB and TAR use selected header, length and trailer checks. ZIP is classic and single-volume. CRC checks are limited to supported unencrypted payloads within the expansion allowance. Gzip covers one member with at most 512 MiB expanded. 7z checks header CRCs. Archives are never unpacked into the destination.
- PDF requires a plausible cross-reference destination. Incremental revisions may be missed. SQLite uses the on-disk page geometry and counters. Neither parser proves logical document or database consistency.

There is no general fragment reconstruction, RAID assembly, automatic bad-sector retry, free-space-only scan, resume checkpoint, EWF reader, filesystem browser, or general in-place partition and boot-sector repair. Preserve the raw image and use established specialist tools for those workflows.
