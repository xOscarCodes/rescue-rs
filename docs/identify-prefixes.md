# Comparing short fidentify inputs

The [prefix comparison](../tools/compare_fidentify_prefixes.py) tests each of
the 53 [originals](identify-raw.md#compare-complete-and-truncated-files) both
intact and at shorter lengths. It checks plain and `--check` labels, first
with all readers enabled and then with each file's original selector. For
example, the MP4 sample uses `+mov`, while the calendar uses `+tx?`. AAC and
TGA have no registration in the pinned version and run only in the
unrestricted group.

## What the short labels mean

Upstream passes a zero-filled 64 KiB block to a header callback even when
only a few bytes were read. The Rust [header readers](../src/identify/batch/raw.rs)
emulate this for selected callbacks inside `fidentify`. A missing byte can
complete a magic ending in NUL or turn a partially read counter into zero.
A nonempty prefix consisting only of zeroes can therefore get a plain
`dovecot` label. An empty file remains unknown in Rust. The reference
omits empty files from its output, so comparison lengths start at one byte.

| Prefix of the sample | Plain | Checked | What decides the checked label |
| --- | --- | --- | --- |
| SQLite, 64 bytes | sqlite | sqlite | The change counter and padded version counter disagree, so no page-count check runs. |
| SQLite, 96 bytes | sqlite | unknown | The counters agree and the indicated database exceeds the prefix. |
| BitTorrent, 64 bytes | torrent | torrent | The byte after `d8:announce` is a digit. There is no file check. |
| FITS, 256 bytes | fits | fits | The first axis card lacks its digits. The resulting zero size disables the array check. |
| MP3, 384 bytes | mp3 | unknown | Three bytes suffice to recognize the next frame, which extends past this cut. |

The [stream callbacks](../src/identify/batch/raw/partial.rs) also handle
partial Ogg page headers, QuickTime atoms, CAF and AVI chunks, and gzip
prefixes. Gzip inflation is bounded to 4,095 bytes of output. The code
approximates the pinned zlib callback's single-byte buffering by replaying
a short stream without its last compressed byte. BGZF and some gzip
subtypes are outside this fallback. The new atom, CAF and AVI fallbacks
operate on at most one 64 KiB block. The XZ footer fallback looks for
`YZ` in that first block.

Padding never extends the input view. Header-only matches have no integrity
rating or measured end. These rules do not change the native `identify`
command or the scanner. For instance, the native reader can still measure
the first 380 bytes of the truncated MP3 in the regression test.

## Reproduction

Use Python 3.11 or later, FFmpeg with the encoders in
[compare.py](../tools/compare.py), and a trusted build of the revision in
[NOTICE](../NOTICE). From the repository root run

```sh
export REFERENCE_BIN=/path/to/testdisk/src
cargo build --locked --bin rescue
exe="${CARGO_TARGET_DIR:-target}/debug/rescue"
python3 -B tools/compare_fidentify_prefixes.py --rescue "$exe" --output prefixes.csv
python3 -B tools/compare_fidentify_prefixes.py --rescue "$exe" --limits $(seq 1 512)
python3 -B tools/compare_fidentify_prefixes.py --rescue "$exe" \
  --limits $(seq 513 11 4096) $(seq 4096 512 65536) 12891 17580 17583 2196
cargo test --locked --test fidentify_prefixes -- --include-ignored
```

The default uses 37 limits between 1 and 65,536 bytes. Supply at most
512 lengths with `--limits`. Each run includes the complete original
once and deduplicates cuts of the same length for that original. The CSV
records SHA-256 digests, labels and optional checked sizes. A label
disagreement fails the run. Checked sizes are compared separately.

The reference can report a footer beyond the end of a short input after
processing a longer one. For example, the 96-byte PostScript prefix was
unknown in isolation but received a 100-byte measured end immediately
after the complete 100-byte sample. The script repeats any reference check
that reports an end beyond the input in a fresh process with that file
alone, then records the isolated result.

## Results on Linux

The default run compared 6,628 labels, including intact controls. The
baseline used Rust revision `a6daafa` and the same isolated checks.

| Mode | Comparisons | Same label | Both unknown | Baseline differences | Remaining differences |
| --- | ---: | ---: | ---: | ---: | ---: |
| Plain | 1,690 | 1,042 | 648 | 90 | 0 |
| Checked | 1,690 | 343 | 1,347 | 44 | 0 |
| Plain with selector | 1,624 | 1,021 | 603 | 74 | 0 |
| Checked with selector | 1,624 | 338 | 1,286 | 43 | 0 |

All 95,256 label comparisons in the one-byte sweep through 512 bytes and
all 42,982 in the longer sweep agreed. The three runs overlap and include
the same intact files. Results are specific to this corpus and encoder
versions.

Of the 3,314 default checked comparisons, 68 had identical measured ends,
241 had only an upstream size, 22 had only a Rust size, and 2,981 had
neither. In the two remaining comparisons, both of the intact CAF file,
the C reader reported 12,891 bytes and Rust measured 12,892. Label agreement
alone says nothing about the recovery of a complete file.
