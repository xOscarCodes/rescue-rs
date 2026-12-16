# Validation and coverage

Rescue 0.6.0 is tested on synthetic files and newly formatted disk images. The tests do not exercise failing hardware. Preserve the original and independently check important results.

## Platform results

The [native matrix](https://github.com/xOscarCodes/rescue-rs/actions/workflows/native.yml) builds on each operating system. Publication requires all four jobs and packaging to succeed. The [release notes](https://github.com/xOscarCodes/rescue-rs/releases/tag/v0.6.0) link to the native run for the exact shipped revision. See [download verification](downloads.md) for checksums and signed build provenance.

| Host | Checks | Limits |
| --- | --- | --- |
| Ubuntu 24.04 x86-64 | Rust and frontend builds, tests, CLI recovery and verification, Tauri startup and catalog queries under Xvfb | Other distributions and physical device acquisition |
| Windows Server 2022 x86-64 | Native MSVC builds, tests, release CLI smoke test and WebView2 startup with both catalogs | Interactive picker flows, physical disk acquisition and publisher signing |
| macOS 15 Intel and Apple silicon | Native builds and tests, release CLI smoke test, WebKit startup with both catalogs on each architecture | Older macOS versions, full interactive workflows and Gatekeeper behavior on downloaded files |

GitHub Actions combines both tested Mac slices, checks the architectures, signs the binaries and repeats the smoke tests on an Apple silicon runner. Apple notarization requires a Developer ID Application identity and Apple notary credentials. See the release asset name and notes for the outcome.

On each runner, [disk discovery](../tools/check_devices.py) checks OS inventory metadata without reading physical disk contents. These checks cannot validate acquisition on real devices. The Linux desktop needs GTK 3 and WebKitGTK 4.1. Windows needs the Edge WebView2 Runtime. Keep any included DLLs beside the executables. Build from source if OS security settings block an unsigned or unnotarized build.

## Reproduce the checks

Use current stable Rust. Install the [desktop dependencies](../desktop/README.md), Node.js 22 or newer and Python 3.12. Run from the source root. If you set `CARGO_TARGET_DIR`, pass the actual CLI path to `tools/smoke.py`.

```sh
cargo fmt --check
cargo test --locked --all-targets
cargo test --locked --no-default-features
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked --release
python3 tools/smoke.py
python3 tools/check_devices.py
(cd desktop && npm ci && npm run build)
cargo test --locked --manifest-path desktop/Cargo.toml
cargo build --locked --release --manifest-path desktop/Cargo.toml
python3 tools/check_ui.py
```

On Linux, install dosfstools, mtools, `mkfs.exfat` and `sfdisk` with sector-size support, NTFS-3G tools, TestDisk, e2fsprogs and CPython 3.12 on PATH to include optional tests with `cargo test --locked --all-targets -- --include-ignored`. Set `REFERENCE_BIN` to the directory containing the pinned reference programs and `TESTDISK_BIN` and `PHOTOREC_BIN` to their executable paths. Set `REFERENCE_REPAIR_BIN` to a separate [ncurses and NTFS-3G build](testdisk-cmd.md#compare-with-upstream) for scripted repair checks. Set `RESCUE_TESTDISK` to the [NTFS-enabled build](filesystem-comparison.md#reproduce-on-linux) to compare partial exports. The `--no-default-features` configuration exercises the library separately. These test sets overlap.

At `0d624cc` on Linux, 821 tests passed with optional fixtures enabled. The library-only configuration passed 716 tests with 56 skipped. All 29 desktop backend tests and five frontend tests passed. The packaged CLI test checks all 13 sample outputs and their hashes, both with default TAR handling and with the known TAR record size. The [script preview](photorec-preview.png) found three JPEG or PNG candidates on the 16 MiB sample and saved no files. A subsequent export verified all three. The [desktop signature picker](compatibility.png) was also exercised on an isolated Linux display. With PhotoRec compatibility and fragment search enabled, all 13 saved files verified against the run manifest.

The [official Python MCP client test](../tools/mcp_smoke.py) negotiated protocol `2025-11-25` with 22 read-only tools and 50 total tools without device grants when writes were explicitly enabled. It exercised checked directory identification, PhotoRec selection and session import, TestDisk analysis and image quotas, progress, scope enforcement and recovery using the release CLI. To repeat in a Python virtual environment run `python -m pip install 'mcp>=1.22,<2'` and `python tools/mcp_smoke.py target/release/rescue`.

The [MCP recovery checks](mcp.md#check-repairs-with-independent-tools-on-linux) also cancelled a sparse 4 GiB scan and verified continued access in the same session. TestDisk and `sfdisk` confirmed two partition ranges on each of four damaged GPT images after repair through both `rescue_repair_gpt` and `rescue_testdisk_copy`. All eight output images matched their originals. Both headers missing prevented a write. On a quick-formatted FAT12 volume, recovery restored 42,006 bytes across two files and refused a quota one byte below that total. FAT32 recovery matched 13 live files, a deleted 131,120-byte file and the original image. A separate external journal test matched the reference replay outside the independently checked ext superblock and rejected three invalid volume lengths. Across nine NTFS repairs, Rust and `ntfscat` exported the same 253,744-byte payload.

## What the tests exercise

- Image acquisition with simulated short reads, media errors, sector substitution, cancellation and interrupted-copy checks. Compressed E01, Ex01 and S01 inputs include a split E01 set, exact decoded bytes and a missing-segment failure.
- Byte-exact recovery across chunks with one or multiple workers, a sparse range crossing 4 GiB, embedded files, corrupt checksums, false positives, output limits, cancellation, path collisions and changed source metadata.
- An automatically recovered PNG split across 128 runs, reordered pieces before the header, shuffled ten-unit payloads, JPEG layouts with two gaps, ambiguous mappings, free-space scans and verification of saved ranges. Explicit maps cover non-aligned fragments and digest-guided permutations. The release smoke test reconstructs a split gzip payload, changes a saved file and checks that verification fails.
- Journal replay on new images, including committed and incomplete transactions, revoked blocks, circular logs, checksums and source preservation. Linux comparisons use `e2fsck -E journal_only` on six internal and six external ext configurations. A [desktop ext4 test](journal.png) produced the same bytes as the CLI and passed `e2fsck -fn`.
- Explicit and inferred MBR and GPT layouts, logical partitions, TestDisk log import and export, FAT root and mirror checks, NTFS boot reconstruction and MFT mirror repair on copies, extent validation and read-only verification of exported directory trees.
- GPT checksums, MBR and GPT reconstruction, boot records, legacy labels, named and deleted records, compressed and sparse data, file forks and allocation chains. A separate HFS+ image generated with xorriso yielded 201 byte-identical regular files. The symbolic link was skipped.
- A Linux AddressSanitizer run at `acf26a3` completed 100,000 executions in 648 seconds using a retained corpus, seed 326493 and the included signature dictionary with a 4 KiB input limit. Cases included direct fragment passes, PhotoRec estimates and TAR padding. No crash, invariant failure or timeout occurred. This run preceded the final file-lock and plain identification changes.
- A Linux AddressSanitizer [libFuzzer smoke run](../fuzz/README.md) completed 100,000 executions in 491 seconds on `457a990` using a retained corpus, a 4 KiB maximum input size, seed 326493 and the included signature dictionary. The target exercises deep partition discovery, script parsing, alignment, fragment handling, identification and metadata parsing. A second run on the `9ac4373` tree completed 100,000 executions in 496 seconds after the JPEG and ext selector changes. Both preceded the later indirect block and identification changes. No crash, timeout or invariant failure occurred. This run cannot establish exhaustive safety.

The desktop ran on a virtual Linux display at [1100 × 760](desktop.png) and [800 × 600](desktop-small.png). Automated interaction selected an image and a destination, started recovery, verified all 13 saved files and opened a [FAT directory with live and deleted entries](browser.png). Tests used an isolated GTK/WebKit installation with a relocated helper path. GTK logged widget event warnings during scripted picker interactions. All selections and verification completed.

Further desktop interaction on Linux copied a FAT folder and [verified its contents](copy-verified.png), selected a backup boot record and checked the [partial NTFS confirmation](partial-ntfs.png) using simulated cluster reuse. The backend tests cover cancellation and copy quotas separately.

## Upstream comparisons

| Test set | Result |
| --- | --- |
| [TestDisk partitions and PhotoRec slots](architecture.md#verification) | All 16 partition layouts and 30 selection ranges matched on the tested images. |
| [Listing and export](filesystem-comparison.md) | 63 of 63 files on ten images matched their originals, including 20 deleted entries. Rescue also showed three NTFS system paths. |
| [PhotoRec scripts](photorec-cmd.md#reproduce-the-comparison) | 43 of 44 cases returned the same bytes. With two pairs of colliding sector names, Rescue preserved all eight files and PhotoRec left six. Seven cases also checked inferred grid sizes and offsets. An additional five scripts and two sessions distinguished `DB` from `db`. |
| [Block estimates](photorec-blocks.md) | 56 additional cases matched PhotoRec on three block sizes, including 12 cases where neither program saved a file. A separate [188-case fixture](photorec-more-blocks.md) matched 140 exports and 48 rejections on each of eight block sizes. |
| [PhotoRec sessions](photorec-session.md#reference-check) | Recovery positions, file counts and bytes matched the C resume command on two saved checkpoints. |
| [FAT unformat](fat-unformat.md) | All six post-format paths, file bytes and inferred cluster sizes matched across FAT12, FAT16 and FAT32. On intact volumes, Rescue ignored allocated files. Batch exports after formatting matched all six originals under both space filters. |
| [Advanced TestDisk commands](testdisk-cmd.md) | 21 upstream invocations covered six ext searches, one byte-exact 32 MiB partition export, eight boot record comparisons and six HFS header comparisons. |
| [Scripted copy repairs](testdisk-cmd.md#compare-with-upstream) | 16 repaired images matched TestDisk byte for byte. Additional scripts matched entire images for MBR clearing, boot code and reconstruction. GPT reconstruction matched slots, types, partition ranges and contents. Four boot reconstructions matched the required FAT and NTFS geometry and restored the original file. Boot code and other generated fields can differ. |
| [Temporary partition selections](testdisk-selection.md) | Copies matched for six type selectors and two temporary partitions. An Apple partition example returned two FAT32 files in Rust and none in the C root listing. |
| [Partition recovery](partition-recovery.md) | 24 cases covered damaged and intact tables. On 21 repaired or rebuilt copies, both tools found all 38 expected ranges and exported 36 matching files. |
| [Metadata callbacks](metadata.md#development-checks) | 17 of 20 new dates and 17 of 18 recovered name stems matched directly. Differences in the remaining values are documented. |
| [Checked identification](comparison.md#checked-fidentify-labels) | All 790 labels or unknowns agreed for both the full catalog and the original format selector. [Labels also matched](identify-raw.md#checked-comparisons-on-the-same-originals) on the 53 complete originals and 512- and 1,024-byte prefixes. The [short-prefix sweep](identify-prefixes.md) covers lengths starting at one byte. Sizes and dates are separate comparisons. |
| [Plain identification](identify-raw.md) | 790 registrations agreed with and without the family filter. Unrestricted labels also matched for the 53 originals at full size and with 512- and 1,024-byte limits. |
| [Specialized identification](identify-only.md) | 118 camera and filesystem label comparisons and [134 additional header comparisons](identify-legacy.md) matched the pinned fidentify build. |
| [Sector order and noise](permutations.md) | The 0.6.0 fragment search recovered all 240 sector orders and all 60 placements on pseudorandom data. These cases reuse five four-sector files. |
| [Fragmented layouts](fragment-comparison.md) | 25 of 25 original hashes matched with `--fragments`. Five overwritten controls produced no result. |
| [Progressive JPEG](progressive-jpeg.md) | All 96 sector arrangements matched exactly and both overwritten controls were rejected. |
| [Multi-member ZIP](zip-members.md) | All ten fragmented layouts matched the bytes and source runs. Six damaged controls were rejected. A separate [stress check](zip-assembly.md) matched 154 of 156 shuffled layouts and omitted two. A further 959 of 966 layouts matched both the archived bytes and original sector locations. |
| [Carving sparse signature probes](carving-comparison.md) | With `--photorec-compat`, both programs saved the same bytes and suffix for 181 of 782 and skipped 601. With `--extended` alone, Rescue missed 19 and used different suffixes for four. |
| [Registrations on pseudorandom data](registration-probes.md) | The same 782 signatures produced 226 matching files and 555 matches where neither program saved a file. PhotoRec extended one FBX output with zeroes. Rust declined it. |
| [Nonempty variants](variant-checks.md) | All 24 checked upstream labels matched, and Rust reproduced each generated input exactly. |

## Comparison on a known image

The larger [upstream comparison](comparison.md) uses the pinned 7.3-WIP sources and measures 53 complete fixtures, six partition layouts and 790 isolated signature probes. Extended mode matched 52 originals byte for byte. The remaining TAR output omitted optional padding. With the known TAR record size, all 53 matched exactly. These results cannot establish equivalence for other files, media or failure modes.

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

Both tools located all 13. Rescue matched 12 original hashes and PhotoRec matched 10. Each length match in the table was also a hash match. The Rust TAR output ended after two zero blocks, preserving the archived member and omitting optional record padding. With `--tar-blocking-factor 20` Rescue also reproduced the padded TAR, matching all 13 original hashes. The longer reference outputs included zero-filled space up to the next header. The same Rust engine found six additional contiguous AIFF, AU, ICO, Ogg, PSD and TIFF samples with the expected lengths. These are examples of boundary behavior on specific inputs. They do not estimate real-media recovery rates.

## Coverage and performance

See the [format inventory](formats.md) for all 790 source registrations and the [benchmark](benchmark.md) for individual throughput and memory measurements. The inventory compares signature triggers and strategies for finding file ends. It cannot establish that every C callback or all variants behave identically.

Metadata readers follow multiple extents where records survive. Without that metadata, [automatic fragment search](fragments.md) is bounded. Pieces before the header are supported in the same search extent. [Explicit assembly](guide.md#assemble-known-ranges) accepts a map of up to 65,536 ranges. Shared external journals, ext4 fast commits, decryption and repairs to the original drive are unsupported. Estimates can include unrelated bytes. A verified output can still be incomplete.
