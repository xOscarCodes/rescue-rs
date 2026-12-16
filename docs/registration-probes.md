# Signatures on pseudorandom data

A file header surrounded by zeroes can hide differences between two readers. For example, PhotoRec checks that a JKS header declares at least one entry. All-zero fields never reach its fallback. This experiment puts each registration on the same deterministic pseudorandom background and compares the actual results with the [pinned C tools](../NOTICE).

## Reproduce on Linux

Set `REFERENCE_BIN` to the directory containing trusted `photorec` and `fidentify` executables built from that revision. Run in a checkout with Python 3.11 or newer.

```sh
cargo build --locked --release --bin rescue
exe="${CARGO_TARGET_DIR:-target}/release/rescue"
python3 -B tools/compare_fidentify.py --rescue "$exe" --noise --unchecked plain.csv
python3 -B tools/compare_fidentify.py --rescue "$exe" --noise checked.csv
python3 -B tools/compare_carving.py --rescue "$exe" --noise --photorec-compat carves.csv
cargo test --locked --test registration_compat -- --include-ignored
```

[The fixture builder](../tools/compare.py) derives 65,536 bytes with SHAKE256 on the ASCII string `rescue-registration-v1`. It replaces only the registered bytes at the specified offset. For the separate [carving experiment](carving-comparison.md), the region starts at byte 4,096, with the same two PNG controls and 16 KiB separator as the original zero-filled probes. The script verifies saved bytes, extensions, the recovery manifest and source immutability.

## What the comparisons measure

- **Plain labels** exercise [header checks](../src/identify/batch/registration.rs), including minimum field values, byte order and checked offsets. Several C callbacks return a label even when a length field exceeds the supplied file.
- **Checked labels** apply the winning header's data or file check when present. Some callbacks set only a minimum for carving. The C identification command can still return the label when that minimum is larger than the file. Rescue leaves header-only results without a measured size or integrity rating.
- **Saved files** exercise the bounded [compatibility readers](../src/compat/permissive.rs) for AMR frames, EVT chunks, ISO descriptors, JKS, Mozilla JSONLZ4, encrypted RAR headers, RealMedia and XZ footers, plus text, calendar, email and XML headers. The new fallback results are estimates. A footer found in unrelated data can give a false end. No estimate extends beyond the selected bytes.

These are malformed inputs by design. Agreement on a false positive measures how closely the decision follows the reference. It cannot establish that a file is valid. Use normal structural checks first and review estimated copies independently.

## Results

| Operation | Same label or saved file | Neither | Different |
| --- | ---: | ---: | ---: |
| [Plain identification](comparison/fidentify-noise-plain.csv), with and without a selector | 324 | 466 | 0 |
| [Checked identification](comparison/fidentify-noise-checked.csv), with and without a selector | 235 | 555 | 0 |
| [Compatibility recovery](comparison/carving-noise.csv) | 226 | 555 | 1 |

The recovery test uses only the 782 registrations enabled for carving. Both PNG controls matched in every image. The one difference is FBX, registration 140. The C program saved 159,469 bytes. Its first 81,920 bytes matched the image, followed by 77,549 zero bytes. At that point the source contains the second PNG. The C file does not include it. Rust found no FBX footer in the range before that next header and rejected the estimate. Both tools saved the PNG intact. Rescue preserves the source and never extends a recovered file with synthetic data to match a reference result.

Compare the [zero-filled inputs](carving-comparison.md), [valid originals and their prefixes](identify-raw.md) and [fragmented layouts](fragment-comparison.md) separately.
