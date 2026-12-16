# NTFS file recovery

Use a stable raw image or EWF set of the volume or the entire disk. Supply the byte offset of the NTFS boot sector as `base`. The library operations take a cancellation token and open the image read-only. The engine uses safe Rust and requires no mounted filesystem or NTFS library.

## Recovering a deleted file

List the deleted entries. Replace `NUMBER` with the stream ID from this listing and choose a new destination on separate storage.

```sh
rescue --json fs-list image.dd --deleted
rescue fs-recover image.dd --id NUMBER -o recovered.bin
```

Ordinary recovery requires `recoverable = true`. If the volume bitmap shows that another file may now use some of the clusters, the listing can still give two estimates for a validated deleted NTFS stream.

* `recoverable_percent` counts free clusters and sparse holes as a share of all mapped clusters, rounded down to a whole percent. Resident data scores 100. The estimate applies separately to each stream.
* `lost_bytes` counts initialized logical bytes in clusters now marked in use. It excludes sparse holes, uninitialized tails and unused space beyond the file's logical end.

For example, a file of 8,315 bytes occupies three 4,096-byte clusters. If the middle cluster is in use, the listing reports 66% potential and 4,096 lost bytes. If only the last cluster is in use, the same 66% corresponds to 123 lost bytes. A free cluster may already have been overwritten and released again.

**To accept missing content**, use the following command instead of ordinary recovery.

```sh
rescue fs-recover image.dd --id NUMBER --partial-ntfs -o recovered.bin
```

The exporter removes reused spans from the data read plan and writes zeros in their place. The file keeps its original logical length. The Rust function `ntfs::recover_partial(image, base, id, destination, cancel)` returns a `PartialReport` with the ID, size, percentage, lost byte count and SHA-256 of the published bytes. Keep this report with the file.

Partial recovery requires a validated deleted stream with a positive estimate. A value below 1% rounds down to zero and prevents export. A missing estimate means the reader could not assess the stream or it was outside the scope of undelete. Reused compressed data, stale references, invalid runs, overlaps with the MFT or allocation bitmaps, and inconsistent record allocation still prevent export. Read errors stop recovery.

For a volume inside a disk image, pass the same `--offset` in bytes to both commands. If the primary boot sector is unusable, see [using a verified backup](fs-backup.md) for `--use-backup` and the required `--length`.

## Choosing and exporting a stream

1. Call `ntfs::list(image, base, cancel, visit)` to receive entries in master file table (MFT) order. Each entry reports its ID, display path, logical byte size, deletion and directory flags, and whether the metadata checks passed. The scan starts at MFT record 16. Some system files under `/$Extend` can appear.
2. Keep the exact ID from this scan. The low 32 bits identify the base MFT record. The high 32 bits hold the stream ordinal, with zero reserved for unnamed data and the remaining streams sorted by their raw UTF-16LE name bytes. A named stream appears as `/folder/file:stream`. IDs apply only to the same unchanged image and volume offset. MFT slots can be reused.
3. Pass the ID and a new destination path on separate storage to `ntfs::recover(image, base, id, destination, cancel)`. The exporter repeats the metadata checks, writes a private temporary file beside the destination, syncs it, checks the source size and modification time, and publishes without overwriting. It returns the lowercase SHA-256 of the logical bytes. Sparse holes and uninitialized tails become zero bytes, so allow space for the full logical size.

For carving, `ntfs::free_ranges(image, base, cancel, visit)` calls `visit(absolute_start, length)` for each maximal run of complete clusters marked free in the volume bitmap, in ascending byte order. These offsets already include `base`. The iterator ignores padding bits. An error from the callback stops the scan.

A callback can receive entries or ranges before a later failure. Discard results if the operation fails. The source metadata check can detect many accidental changes but cannot guarantee a consistent snapshot of a changing file.

## Evidence and limits

The reader validates the boot geometry, FILE record update sequences, attribute sizes, run boundaries, and sequence references in attribute lists. It follows fragmented MFT and file streams, including signed backward LCN deltas and extension records reachable through an attribute list. If the primary bootstrap data is invalid it tries record zero at the MFT mirror. No disk structures are changed.

Paths come from the parent references of surviving file names. The reader selects one preferred name per record, favors long names over DOS aliases, and marks incomplete or cyclic ancestry with an orphan label. Paths are untrusted, lossy display text. The exporter only uses the caller's destination. It exports one stream at a time, without restoring ACLs, timestamps, hard links or directory structure.

By default, the MFT allocation bit and every physical data run of a deleted record must be free. For a live record, they must be allocated. A successful check cannot establish cluster ownership, detect all earlier overwrites or TRIM, or prove that the file is intact. Check recovered content independently. LZNT1 decoding happens during export and malformed compressed data can still cause failure after a positive listing.

The volume must have a readable boot sector, a usable MFT bootstrap and both allocation bitmaps. Torn, nameless, or inconsistent records and stale attribute lists may be skipped. The engine does not replay the transaction log, rebuild directory indexes, carve orphaned MFT sectors, decrypt EFS data, or resolve reparse points such as WOF files. It accepts normal resident and nonresident data, sparse runs and LZNT1 units of 16 clusters up to 4 KiB per cluster.

To bound work, the reader accepts FILE records from 512 bytes through 64 KiB, clusters up to 2 MiB, up to 128 extension records and 2 MiB of combined record space per file, 256 KiB attribute lists, and up to 131,072 runs per stream, including splits at reused clusters. Exports are limited to 1 TiB and the mapped logical allocation must fit within the volume. Allocation validation has a budget of 1 GiB of bitmap bytes examined per bitmap per operation. Parent walks stop at 128 components or approximately 16 KiB of names.

## Reproducing checks

Run `cargo test --no-default-features --lib ntfs` for portable on-disk fixtures. These exercise a fragmented MFT, resident data crossing a protected sector tail, sparse and compressed streams, alternate streams, split attributes, deleted records, free ranges, corruption, cancellation and publication safety.

With NTFS-3G utilities `mkntfs` and `ntfscp` on PATH, run `cargo test --no-default-features --lib ntfs_3g_roundtrip -- --ignored`. This optional test builds temporary 32 MiB compressed NTFS volumes with 512-byte and 4096-byte sectors and compares the exported bytes and SHA-256 with the originals.

With `ntfsundelete` also on PATH, run `cargo test --no-default-features --lib ntfs_3g_partial_undelete -- --ignored`. The test simulates deletion and reuse of the middle cluster in a temporary NTFS image. It compares the percentage and logical bytes against NTFS-3G with zero fill. To include the NTFS-enabled [pinned TestDisk build](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/ntfs_udl.c#L1007), set `RESCUE_TESTDISK` to its absolute executable path. The test checks two deliberate differences. That build copies the reused cluster and keeps trailing cluster slack. Rust masks the reused cluster and omits slack.
