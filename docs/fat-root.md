# Initialize a damaged FAT12 or FAT16 root

**Expert operation.** `init-fat-root` creates an **empty** fixed root directory in a new whole-image copy. Use it only when the original root records are gone and a reader needs a valid directory terminator. This command cannot reconstruct filenames, directory links or files. The source stays read-only.

If you need files, first try [ordinary directory recovery](fatvol.md) on the source. A missing boot sector calls for [boot reconstruction](fat-rebuild.md). Neither operation automatically initializes a root.

## Select the exact volume

For a standalone 1.44 MiB FAT12 image with 512-byte sectors, use a fresh destination on separate storage.

```sh
rescue init-fat-root damaged.img --offset 0 --length 1474560 --sector-size 512 -o empty-root.img
```

For an embedded volume, use the absolute byte offset of the volume's first sector and the exact filesystem length in bytes, excluding partition padding. Both values must align with the logical sector size (512, 1024, 2048 or 4096 bytes). The volume must contain at least 24 sectors. Reserve enough space for the entire source image. Keep the source unchanged.

The Rust API is `rescue::boot::init_fat_root(image, destination, base, length, sector, cancel)`. The paths are `&Path`, the byte range uses two `u64` arguments and the sector size is a `u32`. Pass a shared `&Cancel` token. The result is an `io::Result<String>` with the FAT type, absolute byte range changed (exclusive end), count of orphan chains and number of allocated clusters retained.

## When initialization is allowed

1. A valid FAT12 or FAT16 boot record must describe the supplied volume and two mirrored tables. The fixed root starts just after the second FAT. Its declared size in 32-byte entries must span whole sectors. The command rejects conflicting partition or backup records, FAT32 and exFAT.
2. Both allocation tables must match byte for byte. The program checks their capacity, reserved entries and every chain. It rejects loops, cross-links, invalid cluster numbers and chains ending in free or bad clusters. It allows normal sector rounding and up to one cluster of alignment padding.
3. Every root sector must consist of a single repeated byte. A nonzero fill must set a reserved attribute bit in every directory slot, as happens with an erased `FF` sector. The deletion marker `E5` is excluded. Zero-filled sectors are allowed after the first sector. If the first byte is zero, the root already presents an empty directory and the command stops. It examines the entire fixed area for surviving records, including bytes past any terminator.

The program copies the full image, zeroes the fixed root in the staged file, syncs it and reads back the boot sector, both tables and every root byte before publishing without replacing an existing path. Source size and modification time are checked before and after copying.

## Interpreting the result

The FATs and file data stay unchanged. A subsequent listing will show an empty root. If the FATs still have allocated chains, they remain unreachable from the root. A filesystem checker may report lost clusters, or a mismatch between a surviving boot label and the missing directory label. Keep the original and inspect the copy read-only. A repair utility that frees lost chains can discard evidence needed for recovery.

## Tests

The portable fixtures check embedded volumes, unchanged data and mirrors, broken chains, surviving entries, wrong bounds, cancellation and output collisions. The optional native check formats temporary FAT12 and FAT16 images with no files, damages each fixed root and checks the result with `fsck.fat -n`. It also checks rejection of FAT32.

```sh
cargo test --no-default-features --test fat_root
cargo test --no-default-features --test fat_root native_fixed_root -- --ignored
```
