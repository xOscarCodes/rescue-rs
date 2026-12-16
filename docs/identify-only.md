# Camera and filesystem headers in fidentify

[`src/identify/only.rs`](../src/identify/only.rs) implements eight upstream
registrations marked `recover=0`. The two HFS signatures share one callback.
The `+fat` selector also enables a ninth registration, the FAT volume header
from `file_fat.c`. The module adds no signatures to the recovery scanner.
A matching header alone gives no assurance that the file or volume is intact.

| Selector and label | Upstream source | Required prefix in bytes | Header checks |
| --- | --- | ---: | --- |
| `ctg` | `file_ctg.c` | 8 | Canon DCIM path marker at offset 1 |
| `dsc` | `file_dsc.c` | 591 | Nikon MLT marker at offset 588 |
| `ext` | `file_ext.c` | 24 | Both dot directory entries |
| `ext` | `file_ext.c`, `ext2_common.c` | 100 or 348 | Superblock magic, free and total counts, state, error policy, block size and blocks per group. The 64-bit feature enables both high count fields. |
| `fat` | `file_dir.c`, `fat_common.c` | 44 | Padded dot entries and directory attributes |
| `fat` | `file_fat.c` | 512 | Boot marker and jump, media, geometry, FAT12/16/32 table capacity and root fields |
| `hfsp` | `file_hfsp.c` | 52 | HFS+ version 4 or HFSX version 5, block size and free block count |
| `mft` | `file_mft.c` | 32 | FILE record, update sequence fields, attribute offset, used and allocated bytes |

All offsets start at byte zero of the candidate. For example, a standalone
ext superblock starts here even though it normally sits at offset 1024 in a
filesystem. The helper reads at most 591 bytes and propagates I/O errors.

The C program passes a 65,536-byte window to callbacks even when the file
contains fewer bytes. That window satisfies the DSC callback's 1,024-byte
window requirement. A 591-byte file with the marker is sufficient in both
implementations. Rust rejects any header missing bytes of a required field.
This can differ from C when zero padding would complete a truncated field.

## Reproduce the comparisons

Use a trusted build of the TestDisk revision in [NOTICE](../NOTICE).
Set `REFERENCE_BIN` to the directory containing its `fidentify` executable.

```sh
REFERENCE_BIN=/path/to/testdisk/src cargo test --locked --lib identify::only:: -- --include-ignored
```

The Linux run matched all 118 C labels. It compared 13 generated positive
headers and 46 single-byte mutations twice, first with the individual
selector and then with all six selectors together. The corpus includes
both HFS variants, both ext count widths and all three FAT widths. The
comparison covers ordinary header identification. It omits C's optional
`--check` and `--time` passes and competition with unrelated formats.

The Rust tests separately rejected all 2,819 shorter prefixes of the
positive headers, including empty prefixes. They also checked filtering,
overlapping signatures, integer widening, probe budgets and a backing file
that shrank after its view was created.
