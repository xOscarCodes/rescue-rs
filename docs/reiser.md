# ReiserFS 3.5 and 3.6

Use a stable raw image or a supported EWF set. Supply the volume's absolute byte offset to each command. Substitute an ID from your own listing and choose a fresh output path on separate storage.

```sh
rescue fs-list image.raw --offset 1048576
rescue fs-recover image.raw --offset 1048576 --id 8589934595 --output saved.bin
rescue scan image.raw --offset 1048576 --unallocated --formats jpg,png
```

## What the reader checks

The Rust reader recognizes the 64 KiB superblock location and the historical 8 KiB location. It accepts 1, 2, 4 and 8 KiB blocks and reads both key and stat-data layouts. It requires a cleanly unmounted filesystem with consistent state flags. It validates the journal reservation, allocation bitmaps and free count, then walks the formatted tree in key order. Node levels, child sizes, delimiter keys, item boundaries and data pointers must agree. Tree nodes and nonzero indirect pointers must reference distinct allocated blocks outside reserved areas. Corruption in an unrelated branch can stop the entire walk. Discard any partial listing on error.

`reiser::list` resolves visible links from the root. Names are display-only UTF-8 with replacement for malformed bytes, unsafe controls and separators. Hard links share the same 64-bit ID, formed from the locality in the upper half and object number in the lower half. Preserve every digit. The same names or IDs can describe different files on another snapshot.

`reiser::recover` rechecks reachability and allocation before staging one regular file. It joins direct items and indirect blocks across leaves, materializes explicit holes as zeros and omits padding beyond the recorded length. Empty files are supported. The SHA-256 describes the exported bytes. It cannot prove that the data is intact.

`reiser::free_ranges` checks the tree against the allocation map before returning ascending absolute byte ranges. Bitmaps can be contiguous or distributed across the volume. Free-space carving can find remnants, subject to fragmentation and reuse.

## Limits

- No Reiser4, journal replay, metadata repair, deleted-record traversal or symlink traversal. The private attribute directory is hidden. Export copies file bytes only, omitting ownership, permissions, timestamps and attributes.
- The bitmap limit is 128 MiB, equivalent to a 4 TiB volume at 4 KiB per block. Free-space scans retain a second copy. The tree walk allows two million nodes, one million objects, two million directory entries, 64 MiB of directory bodies and 268,435,456 file block pointers.
- Paths are limited to 512 components, 4096 bytes each and 128 MiB of total path text. File export allows up to 64 GiB and one million physical or zero-filled runs.

## Verification

Run `cargo test --no-default-features --test reiser` for portable generated fixtures. They cover nested directories, hard links, unsafe display names, both pointer formats, partial final blocks, explicit holes, packed tails, bitmap layouts and rejection of corrupt metadata.

An additional Linux check used two 32 MiB regular images created with `mkreiserfs` and populated via `libreiserfscore` 3.6.27. Both passed `reiserfsck --check`. The 3.5 tree had 17 leaves and the 3.6 tree had 19. Each held 500 small text files. All 1,000 exported contents and SHA-256 values matched the generated inputs. Scans counted the expected 6,108 and 6,106 free blocks respectively. Source hashes stayed unchanged. Native tools are unnecessary for the reader and portable tests.
