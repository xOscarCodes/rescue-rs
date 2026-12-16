# Progressive JPEG recovery

Use [fragment search](fragments.md) to try automatic sector joins. For a
known set of ranges, use [assembly](guide.md#assemble-known-ranges) with
`--format jpg`. Both paths validate the entropy data of a progressive
Huffman JPEG (SOF2). A joined JPEG still has **structural** integrity.
Changing a coefficient's sign or a refinement bit can change the picture
without breaking the coding rules. Verify an independent hash when available.

## What the decoder checks

The decoder follows [ITU-T T.81](https://www.itu.int/rec/T-REC-T.81/en),
annexes B, C, F and G. It checks marker
lengths, component selectors, sampling factors, quantization and Huffman
tables, and scan parameters. It distinguishes interleaved coding units
from single-component scans that omit dummy blocks on the right and bottom
edges. The expected block count comes from frame dimensions and sampling.

Each coefficient must be introduced once. A refinement must follow the
preceding approximation level and transmit the next bit. DC scans use
differential predictors or one refinement bit per block. AC scans use a
64-bit mask per block to remember nonzero positions. While counting a run
of zeros, the decoder consumes correction bits for existing coefficients.
It also checks end-of-band runs across blocks, restart intervals and marker
sequence, byte stuffing, padding bits set to one and the final end-of-image
marker. The code skips the inverse transform and does not allocate a pixel
buffer.

The automatic single-jump search remembers up to ten decoder positions,
including the current tables, scan script, end-of-band count, predictors
and unread bits. Checkpoints share mask pages until a trial changes them.
Multi-run trials restart from the header to avoid using state from a
different path. The ordinary JPEG marker parser must independently agree
on the logical end. Competing physical mappings at the first successful
depth block publication, even when they produce identical bytes.

## Limits

* Splices require eight-bit samples, eight-bit quantization tables, one
  to four components, at most ten blocks per interleaved coding unit and
  a complete scan script through bit zero for every coefficient.
* The decoder handles at most 1,048,576 real blocks across all components.
  A full set of masks occupies 8 MiB before page rounding and checkpoint
  copies. It limits the marker walk to 4,096 markers after SOI, excluding
  entropy restart markers. The [shared work budget](fragments.md#limits-and-cost)
  also charges block decoding, mask storage and reads. Large files or
  expensive searches can hit this budget sooner.
* Automatic joins start after the last leading APP or COM segment.
  Inter-scan APP or COM data, arithmetic coding, lossless modes and
  partial-precision scripts are outside the splice validator. An unsupported
  contiguous image can still pass the ordinary marker check. A supported
  stream with malformed entropy can disappear when fragment search is on.
* The search tries up to eight boundaries before each decoder error. Data
  that decodes well past a bad join can put the correct split outside this
  window. No search can establish that a surviving mapping is the original.

## Independent comparison

Two synthetic 43 × 37 RGB images share the same source pixels. Both have
ten progressive scans and 4:2:0 chroma subsampling. One has no restarts.
The other restarts every three coding units. Each occupies four sectors
of a 32 KiB image. These fixtures measure the listed layouts only.

The order test covers all 24 permutations of sectors 8, 9, 10, 11 and
all 24 permutations of sectors 8, 15, 23, 49 for each encoding. Two of
the 96 placements are contiguous. The separate controls repeat the
[seven layouts](fragment-comparison.md#fixtures-and-controls) for each
encoding, including an overwritten third sector in each. The two missing
Rescue outputs with fragment search on were those overwritten controls.

| Mode | Exact orders | Changed | Missing | Exact controls | Changed | Missing |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| PhotoRec paranoid | 2 | 0 | 94 | 2 | 0 | 12 |
| PhotoRec paranoid_bf | 2 | 0 | 94 | 2 | 0 | 12 |
| Rescue contiguous | 2 | 25 | 69 | 2 | 7 | 5 |
| Rescue with fragment search | 96 | 0 | 0 | 12 | 0 | 2 |

The [comparison harness](../tools/compare_fragments.py) compares bytes
and SHA-256 digests against each original, verifies Rescue manifests and
checks the recovered physical ranges. The [Rust tests](../tests/progressive_jpeg.rs)
also cover duplicated sectors, arbitrary unaligned splits, damaged scan
scripts, invalid restart markers, padding, oversized dimensions and
hand-encoded refinement runs.

## Reproduce on Linux

Use the [pinned PhotoRec build](comparison.md#reproduce-on-linux) at
`1656893508ab347212b9694e3fef40e6c26c3be4` with libjpeg-turbo 2.1.5.
Its executable SHA-256 was
`2fc4a77cf464b3038135bcaf08fe8d61edc49ee5ea75eee8733eda193a1b31bb`.
The encoder was Pillow 13.0.0 with libjpeg-turbo 3.2.0. Compare the
printed input digests before comparing results across encoder versions.

| Restart interval | Bytes | SHA-256 |
| ---: | ---: | --- |
| 0 | 1890 | `07961433a52bb92c542d5cb9b656646f6a90762b224905011143b0d5b5e5a375` |
| 3 | 2018 | `dff5e0561b90a2021e5a9a813cf6f5dceda92a0a474c1bcf1c5b78fc8a132c48` |

```sh
cargo test --locked --test progressive_jpeg
cargo build --locked
export PHOTOREC_BIN=/path/to/testdisk/src/photorec
PYTHONPATH=tools python3 -B - <<'PY'
from collections import Counter, defaultdict
from itertools import permutations
from pathlib import Path
import hashlib, io, os, tempfile
from PIL import Image
from compare_fragments import LAYOUTS, SLOTS, compare, sha

reference = Path(os.environ["PHOTOREC_BIN"]).resolve()
rescue = (Path(os.getenv("CARGO_TARGET_DIR", "target")) / "debug/rescue").resolve()
counts = defaultdict(Counter)
pixels = hashlib.shake_256(b"rescue progressive").digest(43 * 37 * 3)
with tempfile.TemporaryDirectory() as home:
    os.environ.update(HOME=home, TERM="xterm", LC_ALL="C", TZ="UTC")
    for interval in (0, 3):
        buf = io.BytesIO()
        Image.frombytes("RGB", (43, 37), pixels).save(
            buf, "JPEG", quality=82, progressive=True,
            restart_marker_blocks=interval)
        data = buf.getvalue()
        print(interval, len(data), sha(data))
        cases = [("orders", "permutation", p)
                 for slots in SLOTS.values() for p in permutations(slots)]
        cases += [("controls", name, p) for name, p in LAYOUTS.items()]
        for group, name, p in cases:
            row = compare(reference, rescue, "jpg", data, name, p)
            assert row["rescue_fragments"] == (
                "missing" if name == "overwritten" else "exact")
            assert row["fragment_limited"] == row["fragment_ambiguous"] == 0
            for mode in ("photorec", "photorec_bf", "rescue", "rescue_fragments"):
                counts[group, mode][row[mode]] += 1
for key, result in counts.items():
    print(key, dict(result))
PY
```
