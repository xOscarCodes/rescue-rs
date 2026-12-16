# Recovering fragmented ZIP members

The [fragment search](fragments.md) can follow several stored or deflated members across gaps in a classic single-volume ZIP. A later run can precede the signature on disk. The directory itself can span several runs and list members in a different order. The recovered file retains the original bytes, names, member order and offsets. Rescue does not extract entries or rewrite the directory.

```sh
rescue --json scan disk.img --formats zip --fragments
rescue recover disk.img --formats zip --fragments -o /mnt/recovery/zip
rescue verify /mnt/recovery/zip
```

## What a successful join means

After the single-gap search, Rescue walks local records in logical order. Each payload must have the declared size and CRC-32. DEFLATE must also consume exactly the declared compressed bytes and produce exactly the declared expanded size. The search retains the verified prefix when it reaches the next damaged record. It uses the same checks for ZIP candidates in the indirect-block pass.

* For stored bytes and single stored DEFLATE blocks, the [CRC search](scatter-crc.md) can combine contributions from separate allocation units. For short compressed payloads and split local names, a required signature in the last unit can narrow the search to one or two remaining positions. A signature only filters trials. Every proposed payload still needs the full checks.
* For signed data descriptors, a surviving central record or descriptor can supply sizes and CRC missing from the local header. The search indexes hints up to 64 units before the signature and up to 16 MiB plus 64 units after it, clipped to the selection and file limit plus the search radius. Conflicts at equal priority disable that hint. See [split headers](zip-assembly.md) for hint ranking. The final mapped descriptor must carry `PK 07 08` and all three correct values.
* Directory entries must cover the local records exactly. Rescue compares names, flags, methods, member offsets, sizes and CRCs, then checks the directory length, offset and entry counts. The last unit must include a complete checked field in the end record. This avoids accepting a stray zero byte in adjacent slack as the high byte of the comment length.
* The normal ZIP probe validates the complete mapping again. The finding keeps ZIP's structural integrity label. The [portable tests](../tests/zip_members.rs) compare recovered bytes, SHA-256 and absolute source runs. They also check ambiguous addresses, sector reuse, damaged records, block sizes and indirect-block recovery.

The multi-run walk requires consecutive local records followed by a classic directory and end record. It excludes encryption, unsupported codecs, ZIP64, split volumes and unsigned descriptors. Missing hints, splits in variable-length metadata, large search distances and [work limits](fragments.md#limits-and-cost) can prevent recovery. A descriptor can remain unresolved when both physical copies of its fields straddle gaps. Checksums can collide, and comments and some metadata lack independent checks. Verify against a trusted digest whenever possible.

## PhotoRec comparison

The [recorded results](comparison/zip-members.csv) cover 18 synthetic 32 KiB images. Two Python ZIP writers produced the same three members using STORE, DEFLATE and STORE. The seekable archive uses local sizes and occupies 3,144 bytes. The streaming archive uses signed descriptors and occupies 3,192 bytes. Both directories cross the last sector boundary.

| Search | Exact among 10 fragmented | Exact among 2 intact | Files saved from 6 damaged |
| --- | ---: | ---: | ---: |
| PhotoRec `paranoid` | 0 | 1 | 0 |
| PhotoRec `paranoid_bf` | 2 | 1 | 1 changed |
| Rescue default | 0 | 2 | 0 |
| Rescue `--fragments` | 10 | 2 | 0 |

The five fragmented layouts per archive cover two gaps, three gaps, a separate directory split, an earlier tail and shuffled sectors. PhotoRec's two exact fragmented outputs were the seekable two-gap and three-gap layouts. The damaged controls flip one payload bit, flip one directory CRC bit or replace a sector. PhotoRec brute force saved a changed 3,144-byte archive after a payload bit flip. The harness verifies the terminal PhotoRec pass and checks source immutability. For Rescue it also checks the manifest, validates output hashes and compares the reported ranges to the known sector order.

### Additional shuffled layouts

The optional `--stress` check uses Rescue alone. It generates two to seven members per ZIP, with pseudorandom data, varied member lengths, both writer modes and shuffled allocations in zero or pseudorandom backgrounds. It skips four of 160 seeded archives that occupy fewer than three sectors. The [revised search](zip-assembly.md) recovered **154 of 156** with both exact bytes and exact source runs. It omitted seeds 27 and 40. The script prints those misses separately from the comparison CSV.

Seed 40 illustrates why the run checks matter. An earlier search used the next physical sector for a lone zero byte at the end of the archive. This reproduced the complete SHA-256 digest with a wrong address. The final search rejects that layout. These synthetic counts cannot predict recovery on other images.

## Reproduction

Use the [pinned PhotoRec build](comparison.md#reproduce-on-linux) at `1656893508ab347212b9694e3fef40e6c26c3be4`. The recorded run used Python 3.12.14 and zlib 1.3.2 for fixture generation. The harness prints binary digests and requires an unused CSV path.

```sh
cargo test --locked --test zip_members
cargo build --release --locked
REFERENCE_BIN=/path/to/testdisk/src python3 -B tools/compare_zip_members.py --stress zip-members.csv
diff -u docs/comparison/zip-members.csv zip-members.csv
```

```text
2fc4a77cf464b3038135bcaf08fe8d61edc49ee5ea75eee8733eda193a1b31bb  photorec
bcc63bf86731bba270e773b500e2aea84cdde4b918d50ab1c355bbc2a1c93cba  rescue
```
