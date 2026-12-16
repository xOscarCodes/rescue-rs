# Four-sector permutation tests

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
and a new output path. The baseline at `457a990` used Python 3.12.14 and the
[same executables](fragment-comparison.md#reproduce-on-linux) as the
35-case comparison. Supply the 0.5.0 CLI for a baseline check.

```sh
REFERENCE_BIN=/path/to/testdisk/src python3 -B tools/compare_fragments.py \
    --permutations --rescue /path/to/rescue-0.5.0 permutations.csv
diff -u docs/comparison/permutations-0.5.csv permutations.csv
```

Omit `--permutations` to run the original gap and overwrite tests.
