# Validation and coverage

Rescue 0.2.0 was built on x86-64 Debian Linux. The tests used synthetic files and newly formatted disk images. No physical storage device or failing drive was used. Keep the original media and independently check important results.

## Platform results

| Kit | Checks performed | What remains unverified |
| --- | --- | --- |
| Linux x86-64 | 231 library, CLI and integration tests passed, including the two optional formatter tests. Six desktop backend tests passed. The release app recovered and verified the sample through GTK file pickers. | Hardware acquisition, other distributions and real damaged drives |
| Windows x86-64 | Cross-built with MinGW. Under Wine 10, 223 tests and six desktop backend tests passed. Two formatter tests were skipped. The release CLI passed the recovery, acquisition and tamper checks. | Native Windows, device paths, WebView2 UI and OS security prompts |
| macOS 12+ Intel and Apple silicon | Cross-linked CLI, desktop and Rust test executables for both architectures. Checked the two universal binaries for correct slice bytes, CPU types and system library paths. | No macOS execution, real SDK build, signing, notarization or Gatekeeper check |

The Linux desktop needs GTK 3 and WebKitGTK 4.1. Windows needs the Edge WebView2 Runtime. Keep the included loader DLL alongside the desktop executable. Windows and macOS downloads are development builds without publisher signatures. Build locally if OS security settings block launch.

The macOS cross-build used Zig’s linker, system library declarations and framework stubs, including WebKit and UniformTypeIdentifiers declarations derived from Rust FFI bindings. Xcode and its SDK were unavailable. A successful link cannot verify symbol availability on the target OS. Use a native Mac with Xcode Command Line Tools for production builds. The repository includes a [native CI workflow](../.github/workflows/native.yml) for all four targets. The workflow was not run on GitHub.

## Reproduce the checks

Use current stable Rust. Install the [desktop dependencies](../desktop/README.md), Node.js 22 or newer and Python 3.12. Run from the source root. If you set `CARGO_TARGET_DIR`, pass the actual CLI path to `tools/smoke.py`.

```sh
cargo fmt --check
cargo test --locked --all-targets
cargo test --locked --no-default-features
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked --release
python3 tools/smoke.py
(cd desktop && npm ci && npm run build)
cargo test --locked --manifest-path desktop/Cargo.toml
cargo build --locked --release --manifest-path desktop/Cargo.toml
```

On Linux, install `mkfs.fat`, `mkfs.exfat` with sector-size support, `mkntfs` and `ntfscp` on PATH to include optional tests with `cargo test --locked --all-targets -- --include-ignored`. The library-only run passed 221 tests with two skipped. Counts for separate configurations overlap.

## What the tests exercise

- Image acquisition with simulated short reads, media errors, sector substitution, cancellation and interrupted-copy checks. Compressed E01, Ex01 and S01 inputs include a split E01 set, exact decoded bytes and a missing-segment failure.
- Byte-exact recovery across chunks with one or multiple workers, a sparse range crossing 4 GiB, embedded files, corrupt checksums, false positives, output limits, cancellation, path collisions and changed source metadata.
- Single-gap fragment joins, ambiguous mappings, free-space scans and verification of saved ranges. The release smoke test reconstructs a split gzip payload, changes a saved file and checks that verification fails.
- GPT checksums, MBR and GPT reconstruction, boot records, legacy labels, named and deleted records, compressed and sparse data, file forks and allocation chains. A separate HFS+ image generated with xorriso yielded 201 byte-identical regular files. The symbolic link was skipped.
- A Linux AddressSanitizer [libFuzzer smoke run](../fuzz/README.md) completed 12,000 executions with 4 KiB maximum input size, seed 326493 and the included signature dictionary. No crash, timeout or invariant failure occurred. This run cannot establish exhaustive safety.

The desktop ran on a virtual Linux display at [1100 × 760](desktop.png) and [800 × 600](desktop-small.png). Automated interaction selected an image and a destination, started recovery, verified all 13 saved files and opened a [FAT directory with live and deleted entries](browser.png). Tests used an isolated GTK/WebKit installation with a relocated helper path. GTK logged widget event warnings during scripted picker interactions. All selections and verification completed.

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

## Coverage and performance

See the [format inventory](formats.md) for all 790 source registrations and the [benchmark](benchmark.md) for individual throughput and memory measurements. The inventory compares signature triggers and strategies for finding file ends. It cannot establish that every C callback or all variants behave identically.

Metadata readers can follow multiple extents where records survive. Without that metadata, [fragment search](fragments.md) supports one forward gap for five families. Unsupported cases include arbitrary fragment permutations, journal replay, encrypted volume recovery and repairs to the original drive. An estimated result may include unrelated bytes. A verified output may still contain incomplete data.
