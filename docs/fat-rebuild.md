# Recover FAT12, FAT16 and FAT32 metadata

Work on a stable regular image. Use separate storage for a **new whole-image copy**. Keep the original, inspect the result read-only and recover files to another destination. Never boot a repaired image. Structural consistency cannot prove file contents survived.

## Command examples

For a 64 MiB standalone FAT volume with erased boot records, rebuild a separate copy.

```sh
rescue rebuild-fat erased.img --offset 0 --length 67108864 --sector-size 512 -o rebuilt.img
```

For a different 64 MiB volume with a working boot record, compare allocation tables first. Only run the second command when the comparison identifies a donor.

```sh
rescue compare-fat damaged.img --offset 0 --length 67108864 --sector-size 512
rescue repair-fat damaged.img --offset 0 --length 67108864 --sector-size 512 -o repaired.img
```

## Choose the operation

| Evidence available | Rust library call in `rescue::boot` |
| --- | --- |
| A surviving FAT32 primary or backup | [`repair`](boot.md) restores its damaged counterpart |
| Erased boot sector, matching allocation tables and live directories | `rebuild_fat(image, destination, base, length, sector, cancel)` |
| Valid boot sector and two mirrored allocation tables | `compare_fat(image, base, length, sector, cancel)` reports both table positions, checks and the number of sectors that differ |
| A comparison identifies a single usable donor | `repair_fat(image, destination, base, length, sector, cancel)` repeats the checks and repairs the other table in the copy |

Paths are `&Path`. Supply the exact volume start and length in **bytes** as `u64` values, and its logical sector size in bytes as a `u32` (512, 1024, 2048 or 4096). Both positions must be aligned and the volume must contain at least 24 sectors. Use a start of zero for a standalone volume. Exclude partition padding. A blank boot sector leaves no independent record of the exact final sector, so a slightly wrong length may still yield plausible geometry. The final argument is a shared `&Cancel`. Each call returns `io::Result<String>`.

For an intact FAT12 or FAT16 boot record with an unusable fixed root, the separate [expert root initialization command](fat-root.md) can create an empty root on a new copy. Boot reconstruction and mirror repair never clear directory records.

## How a rebuild works

For a primary sector entirely filled with zeroes or `FF`, the engine searches for two byte-identical allocation tables. Their positions give the reserved sector count and table length. The search tests powers of two from 1 through 128 sectors per cluster. It checks the table capacity, reserved entries and every live short directory entry. A recognizable conflicting filesystem, surviving backup, missing evidence or multiple matching layouts stops the rebuild.

* On FAT12 and FAT16, the fixed root directory must contain a live child directory. Its entry gives a cluster number. Matching that number to the child's physical `.` entry and checking its `..` link establishes possible data starts. Each candidate must account for the full live tree. If only the boot signature at bytes 510 and 511 is erased (`00 00` or `FF FF`) and the remaining boot parameters validate, the engine can restore just the signature using matching tables and live file or directory evidence.
* On FAT32, a full reconstruction requires the conventional root at cluster 2. A valid FSInfo signature at sector 1 enables its pointer. When both sectors 1 and 7 have the expected FSInfo signatures, sector 6 must be blank and receives a backup of the new primary. Otherwise the engine leaves the backup pointer disabled. It preserves all FSInfo bytes, including potentially stale free-space hints.

A new sector describes a **data volume**. It carries the root label if available, a zero serial, a recovery OEM ID and a non-booting stub. The hidden-sector count comes from the selected start. Legacy BIOS geometry uses 255 heads and 63 sectors per track, or 2 and 18 for a standard 1.44 MiB floppy. The original boot loader, serial number and BIOS geometry cannot be inferred from the tables. Signature-only recovery preserves the other original bytes.

## Mirror comparison and repair

The primary boot parameters must match the selected range and describe exactly two mirrored FATs. A named FAT32 backup must agree with the primary. Each table undergoes a separate check. File chain lengths must match file sizes, child directories must link back to their parents, and all allocated clusters must belong to a single live chain or carry a bad-cluster marker. Deleted entries and long-name slots do not claim clusters.

A repair requires exactly one passing table. Each differing allocation entry in the failing table must be impossible, a self-link or a missing link. The engine declines competing plausible destinations, differing bad-cluster markers, contradictory valid status bits, FAT32 high-nibble changes and padding differences. An I/O failure or exceeded limit aborts the operation. It never chooses the first table by default or combines guesses from two damaged copies.

The repair operations stage a whole raw image beside the requested destination. They sync the copy, read back the metadata, compare the expected table bytes, recheck the live tree and check the source snapshot before publishing without overwriting. Source size and timestamp checks cannot guarantee consistency against concurrent writes.

## Limits and tests

These operations cover conventional mirrored FAT volumes. They exclude exFAT, single tables and active-only FAT32 layouts. Each table is limited to 64 MiB. Each tree check allows 256 MiB of directory allocations and 262,144 child directories. With an erased primary, the first table must start within sectors 1 through 4096, the media byte must be `F0` or `F8` through `FE`, and padding must fit within one cluster plus a sector. The search stops on more than 128 candidate headers in the first range, 16 matching pairs or 32 plausible layouts.

Run the portable fixtures and the optional native check with the commands below. The latter uses `mkfs.fat`, `mmd`, `mcopy` and `fsck.fat` on temporary images. It erases boot sectors, rebuilds the volume, damages a file chain in one FAT, repairs the mirror and compares the extracted file byte for byte.

```sh
cargo test --no-default-features --test fat_rebuild --test boot
cargo test --no-default-features --test fat_rebuild native_formatters -- --ignored
```
