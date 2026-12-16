# Restore one HFS volume header

The following example selects a standalone 64 MiB volume. Replace the offset and length with the actual volume bounds in bytes. Choose a fresh destination on separate storage with space for the **entire logical source image**.

```sh
rescue repair-hfs image.dd --offset 0 --length 67108864 -o new.img
```

The library call `rescue::hfs::repair_header(image, dest, base, length, cancel)` returns the lowercase SHA-256 of the complete new raw image. A numbered EWF input produces a raw image too. Both offset and length must be multiples of 512. Select the filesystem itself, excluding partition padding and any surrounding HFS wrapper. Verify these bounds independently. A [deep inspection](deep-backups.md) can infer a start from a surviving alternate and records the header location in the source field. A surviving header may be stale.

## How the copy is chosen

The primary header starts 1024 bytes into the volume. The alternate starts 1024 bytes before the end. The operation requires **exactly one plausible header** at those positions. It refuses two plausible copies even when their contents differ. For a nonblank damaged copy, the allocation geometry, creation time and Finder volume ID must agree with the donor. A sector filled entirely with zeros or `FF` is treated as erased.

* **HFS** uses the classic master directory block. The allocation area plus its 1024-byte trailer must account for the exact selected length. The bitmap must precede the allocation area. The extents and catalog trees must fit their first three extents, occupy distinct allocated blocks and have consistent B-tree headers. Embedded HFS+ wrappers and additional trailing padding are unsupported.
* **HFS+ and HFSX** require a matching signature and version, a power-of-two allocation block size and an exact block count. The reader checks the extents overflow tree, special-file mappings, allocation of reserved blocks and catalog tree header. For a journaled volume, the journal information block must be allocated and separate from reserved metadata.

The repair replaces only the damaged 512-byte header. It checks both headers and the independent metadata again on the staged file, verifies the source snapshot and publishes without replacing an existing path. A validation failure or cancellation discards the temporary file.

A surviving alternate can contain stale counters, status flags or file mappings. Repair cannot reconstruct two missing copies, reconcile competing versions, replay a journal or establish that the file data is intact. Inspect the new image read-only. See [HFS+ journal replay](hfsjournal.md) for a separate operation on another copy.

## Verification

Run `cargo test --no-default-features --lib --test hfs_repair --test hfsjournal` for portable tests of both directions, damaged metadata, conflicting headers, source preservation, raw and EWF inputs, hashes and cancellation. The header placements and copy directions follow TestDisk's `thfs.c`. The additional checks use the classic `hfs.h` layout and the HFS+ structures described by Apple Technical Note TN1150.
