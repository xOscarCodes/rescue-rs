# Recovering split ZIP headers and compressed payloads

The [multi-member ZIP comparison](zip-members.md) originally recovered 146 of 156 shuffled archives. The revised `--fragments` search recovered **154 of 156** with exact bytes and exact physical runs. It declined the two cases whose last sector contained too little information to identify its source.

```sh
rescue --json scan disk.img --formats zip --fragments
rescue recover disk.img --formats zip --fragments -o /mnt/recovery/zip
rescue verify /mnt/recovery/zip
```

## How Rescue checks a proposed join

* A local header can straddle an allocation boundary even when the fields read from the next physical unit look plausible. Zeros can give the right name and extra lengths by chance. The search tries both the physical successor and alternative continuations at that boundary. It checks the mapped name against the directory.
* Streaming writers may leave the local CRC and sizes blank. The search prefers fields contained in one allocation unit. At equal priority it prefers a directory entry pointing to the local offset over a signed descriptor aligned with the payload. Conflicting hints at equal priority disable that key. When the local offset is cut off, a unique tuple of CRC and sizes from a directory prefix with matching flags, method and name length can guide the search. The mapped descriptor and complete directory must still agree with the actual payload.
* For two to four trailing units the search checks the part of the next required ZIP signature present in the last unit. For three or four it also tries a partial DEFLATE decode at each possible first unit. An error, early stream end or excessive expansion can rule out an order. At most two intermediate positions remain. The full decode must consume exactly the declared compressed bytes and match the expanded size and CRC.
* Every proposed mapping must pass the ordinary ZIP probe. Two accepted run lists at the same search depth are ambiguous, even if their bytes match. The final unit must contain a complete checked field of the end record. A few zero bytes may reproduce the correct SHA-256 digest at the wrong address.

The [fragment limits](fragments.md#limits-and-cost) still apply. Every jump is at most 64 allocation units, all runs must be disjoint and the search stays inside the selected extent. The signature filter considers up to 131 nearby positions for four trailing units. If the estimated work for the filtered orders exceeds 64 MiB, Rescue falls back to the narrower search. Reads, trial decodes and search work share the 128 MiB candidate limit. Even a successful structural check cannot authenticate unchecked metadata, comments or the original allocation order.

## Comparison with PhotoRec

The [comparison tool](../tools/compare_zip_assembly.py) replays [the ten earlier misses](comparison/zip-assembly.csv) on synthetic 32 KiB images. It checks PhotoRec's final pass, verifies source immutability and compares recovered bytes with the original ZIP. For Rescue it also checks the copy against the recorded source ranges, runs manifest verification and compares each absolute offset and length with the generator's sector order.

| Search on ten previous misses | Exact | Missing | Changed |
| --- | ---: | ---: | ---: |
| PhotoRec `paranoid` | 0 | 10 | 0 |
| PhotoRec `paranoid_bf` | 0 | 10 | 0 |
| Rescue default | 0 | 10 | 0 |
| Rescue `--fragments` | 8 | 2 | 0 |

Seeds 24, 41, 83, 101 and 141 split local header fields. Seed 109 splits a signed descriptor and a different directory entry. Seeds 0 and 85 require a wider search of compressed payload orders. Seed 27 leaves three bytes in the final unit and seed 40 leaves one. Rescue declined both. The original [18-image comparison](comparison/zip-members.csv) still gives identical results, including rejection of all six damaged controls.

The optional additional check covers seeds 160 through 1159 using Rescue alone. Of the 966 ZIPs occupying at least three sectors, **959** matched both the original bytes and runs, up from 927 before these changes. Seeds 378, 441, 451, 692 and 750 leave fewer than six bytes in the final sector. Seeds 351 and 565 have conflicting descriptor hints and split directory records. No changed file or incorrect run list appeared. These generated inputs cannot predict recovery on damaged media.

## Reproduce

Use the [pinned build](comparison.md#reproduce-on-linux) at `1656893508ab347212b9694e3fef40e6c26c3be4`. The recorded run used Python 3.12.14 and zlib 1.3.2. Use new CSV paths. Each harness prints executable hashes and writes the comparisons to CSV. The randomized counts are printed separately.

```sh
cargo test --locked --lib fragments::
cargo test --locked --test zip_members --test fragments --test scatter_crc
cargo build --locked --release
export REFERENCE_BIN=/path/to/testdisk/src
python3 -B tools/compare_zip_members.py --stress zip-members.csv
diff -u docs/comparison/zip-members.csv zip-members.csv
python3 -B tools/compare_zip_assembly.py --additional zip-assembly.csv
```

| Recorded file | SHA-256 |
| --- | --- |
| PhotoRec | `2fc4a77cf464b3038135bcaf08fe8d61edc49ee5ea75eee8733eda193a1b31bb` |
| Rescue before this change at `a6daafa27f` | `bcc63bf86731bba270e773b500e2aea84cdde4b918d50ab1c355bbc2a1c93cba` |
| Rescue with these ZIP changes | `18ac4fe56e5117405fdc732042acc3bd294e4ba999e43a4bea5d8328a02ad113` |
| `zip-assembly.csv` | `0cd5ad736b16bfc94c886435573807f93b6fcaebca2d615d73137f7a71f7ee2b` |
