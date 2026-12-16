# Clear a legacy MBR table or restore its bootstrap

Use these commands only on an unambiguous whole-disk image with a valid DOS partition table. Each command creates a **new raw copy of the entire image**. Choose an unused output path on separate storage, keep the original and allow space for all media bytes. The two examples are independent operations on the same source.

```sh
rescue inspect disk.img --sector-size 512
rescue clear-mbr disk.img -o no-table.img --sector-size 512
rescue restore-mbr-code disk.img -o testdisk-code.img --sector-size 512
```

Confirm the logical sector size for the source. The default is 512 bytes. Supported sizes are 512, 1024, 2048 and 4096. A larger sector size changes partition addressing. The byte ranges below always refer to offsets within the first 512 bytes.

| Operation | Bytes changed in the copy | Effect |
| --- | --- | --- |
| `clear-mbr` | 446–509 | Zeros the four partition entries. Primary and logical volumes disappear from the table. Volume contents and extended boot records remain on disk. |
| `restore-mbr-code` | 0–439 | Replaces the existing bootstrap with TestDisk's legacy x86 BIOS bootstrap. Preserves all partition entries, types, active flags and logical partition links. |

Both preserve bytes 440–445, including the disk identifier, the existing `55 aa` signature at 510–511, the rest of a larger first sector and all later sectors. Clearing the table does **not** sanitize any data. Restoring the bootstrap replaces any custom loader in the affected range. It cannot restore a missing partition table, a previous custom loader or UEFI boot files.

The library functions are `rescue::disk::clear_mbr(image, destination, sector, cancel)` and `rescue::disk::restore_mbr_code(image, destination, sector, cancel)`. They return a description after publishing the verified output. For selecting volumes and constructing a table, see [MBR reconstruction](mbr.md).

## Refusal and verification

A source must have a signed, nonempty MBR with in-bounds, non-overlapping primary entries and at most one active primary. The validator accepts a single extended container with a forward EBR chain of up to 512 logical volumes. Nonstandard chains and stale fields in unused slots can prevent an edit. A recognized competing filesystem or label, a protective or hybrid MBR, or a GPT header signature at a supported first or final GPT position blocks both operations. A missing signature or an already installed copy of the requested bootstrap also prevents a redundant or speculative repair.

The engine opens regular images read-only. It checks the staged first sector against the source, changes the selected range, syncs the temporary file, compares the entire logical sector and rereads the partition table. For a cleared table it requires an empty layout. For restored code it requires the original partition layout. It checks cancellation and source metadata before publishing without replacement. Keep the source stable throughout the copy.

The recovery program treats the bootstrap as data. It never executes it. Validation confirms bytes and partition interpretation only. It does not certify bootability or BIOS compatibility, particularly on larger-sector media. Do not boot untrusted images.

## Provenance and tests

The legacy i386 bootstrap was written by Neil Turton. The source is TestDisk's [src/parti386.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/parti386.c), copyright © 1998–2008 Christophe GRENIER, GNU GPL version 2 or later. See [NOTICE](../NOTICE) and [LICENSE](../LICENSE).

The array in `src/disk/testdisk_boot.rs` is the first `0x1b8` bytes of `mbr_code_testdisk`, exactly the range copied by `write_MBR_code_i386_aux`. Its SHA-256 is `a258bfc518f4ca8a76914a1194d45d8ec22a98baf22cd903281705e97bdb964c`. The copy-only implementation requires the existing MBR signature. Its table clearing operation follows the 64-byte range in `erase_list_part_i386` and deliberately leaves other label signatures alone.

```sh
python3 tools/check_mbr_boot.py /path/to/pinned/testdisk
cargo test --no-default-features --test mbr_ops
cargo test --no-default-features --test mbr_ops -- --include-ignored
```

The Python checker verifies the pinned C source hash, parses the array as literals and compares every copied byte without compiling or executing it. Portable tests verify the exact differences, parser results, refusal cases, cancellation and protection of existing files. The final command adds an independent read-only `sfdisk --json` check when that utility is on PATH.
