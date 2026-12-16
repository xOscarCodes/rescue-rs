# Reconstruct lost NTFS boot headers

Use this operation when **both boot sectors are lost** but the volume's master file table and mirror agree. If either NTFS boot record still works, use [boot repair](boot.md) to copy that record. If the two tables disagree, see [MFT checks](mft.md).

Work from a stable image and keep the original. The output is a raw copy of the entire image, including any other partitions. Choose a new file on separate storage with enough space for the uncompressed media size.

## Confirm the volume bounds

Supply the exact NTFS volume offset and length in bytes, including the final backup sector. Supply its logical sector size in bytes. The supported sizes are 512, 1024, 2048 and 4096. The offset defaults to zero and the logical sector size defaults to 512.

**Verify these values independently.** The file table can establish cluster size and the number of complete clusters. It cannot distinguish every logical sector size or pinpoint the last sector within a partially occupied cluster. A padded partition length can therefore identify the wrong backup position.

These examples use a standalone 32 MiB NTFS volume with 512-byte sectors. Replace the length, offset and sector size with the values for your image.

```sh
rescue inspect-ntfs damaged.img --offset 0 --length 33554432 --sector-size 512
rescue rebuild-ntfs damaged.img --offset 0 --length 33554432 --sector-size 512 -o restored.img
```

The preview scans the selected volume without creating an output file. Check the reported primary and backup sector positions, table and mirror positions, and cluster, FILE and directory index sizes. All positions are absolute byte offsets in the raw image. Reconstruction repeats the scan on a single open snapshot.

The corresponding Rust functions are `rescue::ntfs::inspect_boot_rebuild(image, base, length, sector, cancel)` and `rescue::ntfs::rebuild_boot(image, destination, base, length, sector, cancel)`. Both return a `BootReport` on success.

## How the evidence is checked

The reconstruction follows TestDisk's `src/ntfs_adv.c` approach to locating the first two FILE records and reading the root directory index.

1. The engine requires erased headers filled with zeros or 0xff, or damaged headers still identifiable as NTFS. It rejects a readable NTFS header, conflicting serials, unrelated headers and evidence of a competing filesystem or GPT.
2. It scans sector-aligned positions throughout the volume. The first two records must identify `$MFT` and `$MFTMirr`. Their data runs must map the discovered location and a separate mirror at the inferred cluster size. More than one plausible primary location stops the operation.
3. The complete mirrored prefix must pass the [MFT consistency checks](mft.md). The named `$Bad` stream of `$BadClus` must corroborate the number of complete clusters. The root directory's `$I30` index supplies the index block size. For a branch, the first referenced INDX block must pass the location and update sequence checks.
4. The engine builds both headers on a staged copy. It checks the copied targets against the source, syncs the file, reads both headers back and repeats the metadata checks. Publication requires unchanged source metadata and an unused destination. A size and modification-time check cannot ensure consistency during concurrent writes.

## What changes

Only the first 84 bytes and the signature at bytes 510–511 of each affected sector can change. The engine preserves each sector's remaining bytes independently. It retains a surviving nonzero serial unless it is all ones. If no serial survives it writes zero and reports `serial_preserved: false`. Legacy track and head counts and the optional checksum are zero. The hidden-sector field uses the selected start sector when representable in 32 bits and zero otherwise.

This creates filesystem access metadata for recovery. Missing bootstrap code stays lost. **Do not boot from the result.** Inspect the copy read-only and verify recovered content independently.

The scan uses a 1 MiB window and limits extra reads of candidate record pairs to 128 MiB. Highly damaged images, unsupported index layouts, missing allocation metadata or an incomplete table can prevent reconstruction. The engine never guesses a default index size, relocates a partition or overrides conflicting evidence.

## Tests

Run `cargo test --no-default-features --test ntfs_rebuild` for generated volumes, ambiguous signatures, inconsistent bounds, cancellation and destination protection. With NTFS-3G's `mkntfs`, `ntfscp` and `ntfsls` on PATH, add `-- --include-ignored`. The optional test erases both boot sectors on temporary 32 MiB images, reconstructs the headers, lists a known file and checks all unaffected bytes and the original source.
