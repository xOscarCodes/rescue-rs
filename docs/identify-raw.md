# Plain and checked fidentify labels

Use `rescue fidentify FILE` for a label at byte zero, or restrict the
readers with an upstream selector such as `rescue fidentify +zip FILE`.
Plain mode omits both `--check` and `--time`. A partial file can receive
a label even when no parser can establish its length. For example, a ZIP
local member named `Song.xml` can identify a Renoise song (`xrns`) before
a central directory becomes available.

[Header callbacks](../src/identify/batch/raw.rs) handle registered
prefixes, nonzero offsets, CAF chunk sizes, flow cytometry fields, EWF
segment numbers, PostScript versus EPS and XML subtypes. The [additional
readers](../src/identify/batch/raw/common.rs) cover JPEG markers and
Huffman tables, PNG-family chunks, GIF color tables, BMP, SQLite, PDF,
7-Zip and ZIP package types. The [media callbacks](../src/identify/batch/raw/media.rs)
inspect RIFF types, QuickTime boxes, EBML document types, ASF stream
properties, TIFF directories, ICO records, PCX, DPX, audio headers,
RTF and bzip2. These callbacks examine at most the first 64 KiB
within the caller's view. The usual boundary readers can still read
further. A header-only result has no measured size or integrity rating.

## How checks affect the label

Use `rescue fidentify --check FILE` to include measured sizes. A checked
label can still describe an incomplete file. For example, upstream
registers no data or file check for bzip2, PCX or JP2. Rescue can return
these labels from a header alone. The RTF callback checks the text
prefix without requiring a closing brace. The XML callback can accept
the `>` in the declaration itself. A failed PDF trailer check suppresses
a competing generic text estimate.

The upstream DPX header requires version 1.0 and reads the declared size
as big endian even for an `XPDS` file. A declared end beyond the caller's
view fails the check. A ZIP archive recognized as a JAR by its manifest
can retain the generic `zip` label because fidentify skips the later
rename step. Rust still checks the ZIP structure before reporting its size.

The dedicated command excludes Rust-only AAC and TGA signatures and
supplemental registrations such as newer Python bytecode. The pinned
Netpbm callbacks require a comment beginning with three printable bytes.
For FITS the upstream size test rejects a nonempty primary array of
less than 2,880 bytes before block padding. These restrictions also apply
in checked mode. The [native identify command](identify.md) and the scanner
retain their own readers and validation rules.

## Reproduce the comparison

Use a trusted build of the TestDisk revision in [NOTICE](../NOTICE).

```sh
export REFERENCE_BIN=/path/to/testdisk/src
cargo build --locked --release
python3 -B tools/compare_fidentify.py --unchecked plain.csv
diff -u docs/comparison/fidentify-raw.csv plain.csv
python3 -B tools/compare_fidentify.py checked.csv
diff -u docs/comparison/fidentify.csv checked.csv
cargo test --locked --test fidentify_raw -- --include-ignored
```

Each [plain comparison row](comparison/fidentify-raw.csv) corresponds to
one of 790 registrations. The script places the signature at its registered
offset in a zero-filled 64 KiB file. The first run enables every family,
and the second uses the original case-sensitive `+HINT`. It checks the
input digests after both implementations finish.

| Plain mode | Same label | Both unknown | Disagreements before | Disagreements now |
| --- | ---: | ---: | ---: | ---: |
| Unrestricted | 238 | 552 | 33 | 0 |
| Original selector | 219 | 571 | 34 | 0 |

The earlier run used Rust revision `b547d6b`. All earlier disagreements
were C-only labels. An all-zero 48-byte prefix can cause Dovecot to win
before a later signature such as MOBI. The [checked comparison](comparison.md#checked-fidentify-labels)
remained unchanged. The [regression suite](../tests/fidentify_raw.rs)
also matched 168 selected C labels or unknowns on synthetic inputs including
one-byte mutations, nested XML tags, size limits and missing trailers.

## Compare complete and truncated files

The [originals comparison](../tools/compare_fidentify_originals.py) requires
FFmpeg and the same binaries as the header comparison. It uses the 13
sample originals and 40 generated files from [compare.py](../tools/compare.py).
It runs unrestricted plain identification on complete files, then on
prefixes of at most 1,024 bytes. Use `--limit` to change the prefix length.
The tool returns a failing status on label disagreements. The [1,024-byte](comparison/fidentify-originals-1024.csv) and [512-byte](comparison/fidentify-originals-512.csv) tables record both labels and the digest of each input.

```sh
python3 -B tools/compare_fidentify_originals.py --output originals.csv
python3 -B tools/compare_fidentify_originals.py --limit 512
```

On Linux, 41 files exceeded 1,024 bytes. All 53 comparisons agreed in
both the complete and 1,024-byte runs, with 46 labels and seven unknowns
per run. The 512-byte run agreed on 45 labels and eight unknowns.
At Rust revision `2455a74`, 18 of the 1,024-byte comparisons yielded
C-only labels. Incomplete files, competing headers and inputs shorter
than the fields read by a callback can still yield different answers.
These comparisons measure labels only. They establish no recovery, size
or date guarantees.

## Checked comparisons on the same originals

```sh
python3 -B tools/compare_fidentify_originals.py --check --output checked-1024.csv
python3 -B tools/compare_fidentify_originals.py --check --limit 512 --output checked-512.csv
```

Both the [512-byte comparison](comparison/fidentify-checked-512.csv) and the [1,024-byte comparison](comparison/fidentify-checked-1024.csv) include complete originals. The checked runs include the sizes printed by the two CLIs. The CSV
`size` column holds the input length, while `upstream_size` and
`rescue_size` hold optional checked ends. The tool reports size differences
separately and leaves a missing end blank.

| Input | Same label | Both unknown | Label disagreements at `5069bee` | Now |
| --- | ---: | ---: | ---: | ---: |
| Complete | 45 | 8 | 2 | 0 |
| First 1,024 bytes | 22 | 31 | 5 | 0 |
| First 512 bytes | 19 | 34 | 6 | 0 |

| Input | Same size | Different size | C size only | Rust size only | Neither |
| --- | ---: | ---: | ---: | ---: | ---: |
| Complete | 33 | 1 | 2 | 9 | 8 |
| First 1,024 bytes | 8 | 0 | 5 | 3 | 37 |
| First 512 bytes | 5 | 0 | 5 | 2 | 41 |

The CAF sample is 12,892 bytes. The C callback subtracts one byte when
it reaches a zero chunk identifier in the padded buffer. Rust reports
the full 12,892-byte extent. The C-only sizes are text prefixes, including
a 507-byte estimate for the 512-byte XML sample. Rust reports sizes only
for structural or checksum matches. This also gives it measured ends for
some files where C prints just a label, including gzip and TAR.

See the [short-prefix comparisons](identify-prefixes.md) for SQLite, BitTorrent, FITS, MP3 and other truncated inputs. The [pseudorandom header tests](registration-probes.md) measure how matching signatures and damaged fields affect the result.
