# Four-sector permutation tests

## Rescue 0.5.1 results

With `--fragments`, Rescue recovered **240 of 240** sector arrangements and **60 of 60** additional placements on pseudorandom data. Each output matched its original bytes and the actual sequence of source ranges. The two experiments reuse five small files. They test the search on specific layouts and cannot predict the success rate on used media.

| Test set | Rescue 0.5.0 exact | Rescue 0.5.1 exact | PhotoRec 7.3-WIP brute force exact |
| --- | ---: | ---: | ---: |
| 24 adjacent orders per format | 102 / 120 | 120 / 120 | 4 / 120 |
| 24 scattered orders per format | 0 / 120 | 120 / 120 | 0 / 120 |
| 12 placements per format on pseudorandom data | 12 / 60 | 60 / 60 | 0 / 60 |

[All 240 arrangements](comparison/permutations.csv) include five intact controls. The additional [60 images](comparison/noise.csv) have 64 sectors of SHAKE256 output seeded with `noise` and a trial byte. The harness places each original at four distinct sector numbers from 2 through 61 drawn with Python’s `random.Random(1023 + trial)`. It leaves unrelated bytes after the final short fragment. Both Rescue versions were checked against the same inputs. See the [0.5.0 noise results](comparison/noise-0.5.csv).

The [JPEG search](fragments.md#limits-and-cost) can now follow a split Huffman table and reuse failed decoding attempts on identical prefixes. The [checksum search](scatter-crc.md) covers a larger set of positions for short PNG, Ogg, gzip and ZIP records. The search still has limited work and distance budgets. JPEG lacks a payload checksum. In the separate [overwrite controls](fragment-comparison.md), neither program could recover missing original bytes.

## Rescue 0.5.0 baseline

With fragment search enabled, Rescue 0.5.0 recovered **102 of 240 originals**
exactly. All 102 used adjacent slots. None of the four search modes recovered
an exact file from the scattered slots. The [baseline CSV](comparison/permutations-0.5.csv)
includes the five intact controls in these totals.

| Search | Exact | Original plus extra bytes | Other changed bytes | No file |
| --- | ---: | ---: | ---: | ---: |
| PhotoRec 7.3-WIP `paranoid` | 4 | 1 | 96 | 139 |
| PhotoRec 7.3-WIP `paranoid_bf` | 4 | 1 | 108 | 127 |
| Rescue 0.5.0 without fragment search | 5 | 0 | 2 | 233 |
| Rescue 0.5.0 `--fragments` | 102 | 0 | 0 | 138 |

Rescue with fragment search recovered every adjacent order for PNG, Ogg,
gzip and ZIP, and six of 24 for JPEG. It reached the work limit once, on
JPEG `10_11_9_8`, and reported no ambiguous mappings. The
[search limits](fragments.md#limits-and-cost) can exclude a layout without
incrementing either counter. Without fragment search, Rescue saved two
changed JPEGs alongside the five intact files.

Both PhotoRec modes saved the intact JPEG, PNG, Ogg and ZIP exactly and
extended the intact gzip to the end of the image. Brute force also saved
12 changed ZIP files from scattered slots.

## How to read the fixtures

The [harness](../tools/compare_fragments.py) splits each of the
[five originals](fragment-comparison.md#fixtures-and-controls) into three
512-byte sectors and a short final piece. Each trial places the four pieces
in a fresh zero-filled 32 KiB image. It tests all 24 orders in both groups.

| Group | Physical sector numbers | Trials |
| --- | --- | ---: |
| Adjacent | 8, 9, 10, 11 | 120 |
| Scattered | 8, 15, 23, 49 | 120 |

The CSV lists sectors in **logical copy order**. For `49_8_23_15`, the
signature begins at sector 49 and the file ends partway through sector 15.
All original bytes survive. These tests isolate ordering and spacing on
small synthetic images. They do not measure recovery rates for used media,
overwritten sectors, competing files or other allocation sizes.

Each program scans the whole image for one family at 512-byte alignment.
The script checks that the source stayed unchanged, verifies PhotoRec's
final pass and compares saved bytes with the original. It runs `rescue verify`,
compares JSON events with the manifest and rereads each reported source range.
For exact Rescue copies, it independently derives the expected ranges from
the layout, merging adjacent pieces and retaining the final byte count.
An inconsistent mapping stops the run. A changed Rescue copy with fragment
search enabled causes a nonzero exit after the CSV is saved. Missing files
remain visible in the CSV along with work-limit and ambiguity counts.

## Reproduce on Linux

Use Python 3.11 or later, the [pinned PhotoRec build](comparison.md#reproduce-on-linux)
and new output paths. The 0.5.1 run at `6190e2f` used the Linux CLI with SHA-256 `cb266cd0dd610a6b2a4d70b5aafec162f7c7bdd4c5903a57ff86f8312ec3da82`.

```sh
export REFERENCE_BIN=/path/to/testdisk/src
python3 -B tools/compare_fragments.py --permutations --rescue target/release/rescue orders.csv
python3 -B tools/compare_fragments.py --noise --rescue target/release/rescue noise.csv
diff -u docs/comparison/permutations.csv orders.csv
diff -u docs/comparison/noise.csv noise.csv
```

The baseline at `457a990` used Python 3.12.14 and the
[same executables](fragment-comparison.md#reproduce-on-linux) as the
35-case comparison. Supply the 0.5.0 CLI for a baseline check.

```sh
REFERENCE_BIN=/path/to/testdisk/src python3 -B tools/compare_fragments.py \
    --permutations --rescue /path/to/rescue-0.5.0 permutations.csv
diff -u docs/comparison/permutations-0.5.csv permutations.csv
```

Omit `--permutations` to run the original gap and overwrite tests.
