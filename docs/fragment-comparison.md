# Carving fragmented files

On 25 synthetic images with every original byte present in separate runs,
Rescue 0.5.0 with [fragment search](fragments.md) saved all 25 files exactly.
PhotoRec 7.3-WIP with brute force saved one exactly. These small fixtures
exercise specific joins. They cannot predict recovery rates on used disks.

| Search | Exact | Different bytes | No file |
| --- | ---: | ---: | ---: |
| PhotoRec `paranoid` | 0 | 10 | 15 |
| PhotoRec `paranoid_bf` | 1 | 13 | 11 |
| Rescue without fragment search | 0 | 3 | 22 |
| Rescue `--fragments` | 25 | 0 | 0 |

PhotoRec recovered the JPEG across a sector of `0xff`. Changing the gap
to `0xa5` left it without a file. Its three additional ZIP outputs with
brute force matched the original length but differed in content. In the first Rescue run two JPEG cases reached the work limit.
Searching layouts with fewer jumps first recovered both the two-gap
and swapped-sector examples. A [separate regression](../tests/fragments.rs)
duplicates the final JPEG sector and checks that Rescue reports ambiguity
instead of choosing a location.

[The sector permutation test](permutations.md) places the same payloads in all 24 possible orders on adjacent slots and repeats the test on widely spaced slots.

## Fixtures and controls

Each 32 KiB image holds one file starting at sector 8. The [harness](../tools/compare_fragments.py)
uses the [sample JPEG](../examples/sample) and wraps a fixed 1,800-byte
payload in a grayscale PNG, two Ogg pages, a single gzip member and a
single-member ZIP. Ogg tests packet framing and checksums with synthetic
data. The test does not decode audio. PNG and gzip use level-zero DEFLATE.
ZIP uses STORE.

| Layout | Physical sectors in logical order | Interruption |
| --- | --- | --- |
| `gap_ff` | 8, 9, 11, 12 | One sector of `0xff` |
| `gap_a5` | 8, 9, 11, 12 | One sector of `0xa5` |
| `two_gaps` | 8, 9, 11, 13 | Two sectors of `0xa5` |
| `earlier_tail` | 8, 9, 5, 6 | Tail before the signature |
| `swapped` | 8, 9, 11, 10 | Final sectors reversed |

Ten controls are separate from the table of results. With sectors
8, 9, 10, 11 intact, both Rescue modes saved all five exactly. Both
PhotoRec modes saved four exactly and extended the 1,823-byte gzip to
the image end at 28,672 output bytes. With sector 10 overwritten by
`0xa5`, neither program saved an exact copy. Both PhotoRec modes saved
four changed files. Rescue saved a changed JPEG with fragment search
off and no files with it on.

## Reproduce on Linux

Use Python 3.11 or newer and the [pinned PhotoRec build](comparison.md#reproduce-on-linux)
with libjpeg and zlib. Python 3.12.14 and 3.13.5 produced identical
[results](comparison/fragments.csv). The script prints executable hashes
and requires a new CSV path. The recorded run used these SHA-256 digests.

```text
2fc4a77cf464b3038135bcaf08fe8d61edc49ee5ea75eee8733eda193a1b31bb  photorec
3d43706d8b3acea95e636d83f433de156f25e7c8826fa6abb5f172de5c6ceacc  rescue
```

```sh
cargo build --release --locked
REFERENCE_BIN=/path/to/testdisk/src python3 -B tools/compare_fragments.py fragments.csv
diff -u docs/comparison/fragments.csv fragments.csv
```

Each run enables only the original family and searches the whole image
at 512-byte alignment. The harness checks PhotoRec's final pass in its log
and counts each saved file once, even when its XML repeats a filename.
It runs `rescue verify` and reads back Rescue's reported source ranges.
It checks the input after every run, compares output bytes directly with
the original and records lengths and SHA-256 digests. Empty size and hash
fields indicate no file. The last two counters apply to `--fragments`.
