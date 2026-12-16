# Recover a volume boot record

Use a stable raw image and a fresh destination on separate storage. Allow space for **the entire source image**, even when repairing a small partition. Keep the original image. A successful repair establishes consistency of the boot records and selected metadata. It cannot establish that files are intact or that boot code is safe to execute.

To list or export files without creating a full image copy, see [Read files using a backup boot record](fs-backup.md).

## Select one volume

Call `rescue::boot::repair(image, destination, base, length, sector, cancel)` with the following arguments.

| Argument | Meaning |
| --- | --- |
| `image`, `destination` | Paths to a regular source image and a new whole-image copy |
| `base` | Absolute byte offset of the volume's first sector, zero for a standalone volume image |
| `length` | Exact volume length in bytes, including the final NTFS backup sector |
| `sector` | Logical sector size in bytes, one of 512, 1024, 2048 or 4096 |
| `cancel` | A shared `&Cancel` token |

Both byte values must be sector-aligned and the range must contain at least 24 sectors inside the image. For an embedded volume a nonzero stored partition offset must agree with the selected start. A partition may include padding beyond the filesystem. Verify the bounds independently before using a partition table entry as the volume range.

Restoring the boot sector requires **exactly one** usable primary or backup. When FAT32 boot sectors are byte-identical and valid, the function can also restore damaged companion sectors if a single direction is supported. It never chooses between two different valid boot sectors. It also refuses ambiguous backup locations, contradictory filesystem evidence and nonblank targets without enough matching metadata. On success it returns a description with the filesystem, restored side, absolute byte positions and byte count.

## What changes in the copy

* **FAT32** checks up to three logical sectors on each side and replaces only eligible damaged sectors. A backup must identify its own sector within the reserved area. The search checks sectors 1 through 31, including the usual sector 6, plus the location named by the primary boot parameters. It then checks later positions in the reserved area for competing copies. When neither record survives the initial checks, the search extends up to the 16-bit reserved-sector limit within the selected volume. Checks include the FAT capacity, reserved FAT entries and the first root directory link. Mirrored tables must agree on that link. The allocation tables remain untouched. The report identifies each changed sector.
* **NTFS** replaces one logical sector at the start or end of the volume. The sector count in the boot record must be exactly one less than the supplied sector count. Checks include cluster and record sizes, the optional boot checksum, and the locations of the master file table and its mirror. FILE record zero at both locations must pass the update sequence checks and map the start of the master file table to the declared cluster. Older NTFS layouts with a midpoint backup are unsupported.
* **exFAT** replaces the entire 12-sector boot region starting at sector 0 or 12. Checks include the extended signatures, all repeated checksum words, heap and FAT geometry, reserved FAT entries and the root link. This supports version 1.0 with one FAT. The checksum excludes the volume flags and usage percentage. When restoring a primary with matching identity, the repair retains its status flags along with the donor's flags and keeps a valid primary usage percentage. A lost primary inherits the backup values, which can be stale. TexFAT is excluded because the backup cannot reliably identify the active FAT.

## FAT32 companion sectors

The primary FSInfo pointer must be 1 and both three-sector groups must fit separately inside the reserved area. A valid donor FSInfo sector has the lead, structure and trail signatures at bytes 0, 484 and 508, with zero reserved bytes. The engine restores a completely erased FSInfo sector with both free-space hints set to the standard unknown value `0xffffffff`. If exactly one signature is damaged and the reserved bytes agree, the engine restores the signature and preserves the target's own hints. Intact FSInfo sectors may legitimately hold different hints.

The optional third boot sector has no checksum. Copying it requires a backup at sector 6, matching FSInfo layouts or a repairable target FSInfo, and a donor with a `55 aa` signature at byte 510. A recognizable competing filesystem or partition table disqualifies the donor. The target must be blank or match the donor except for that signature. Other contents remain untouched. Some formatters leave both third sectors blank. The engine leaves them that way.

## Publication

The source stays open read-only. The engine copies the full image into a private temporary file beside the requested destination, applies the change, syncs it and validates both records again from the staged file. It compares the staged records with the expected bytes, checks the source size and modification time and publishes without replacing an existing path. The metadata checks can catch accidental edits but cannot guarantee a consistent snapshot while another process writes to the image.

This operation cannot rebuild two missing boot records, resolve competing valid copies, repair the file tables, replay a journal or verify all allocations. For a missing FAT boot record or damaged FAT mirror, see [FAT reconstruction and comparison](fat-rebuild.md). Inspect the repaired image read-only before using it for recovery.

## Tests

Run `cargo test --no-default-features --test boot` for the generated fixtures. The FAT32 companion test uses `mkfs.fat` and `fsck.fat -n` on an image with its first three sectors erased. The multi-format native test uses `mkfs.fat`, `mkfs.exfat` with sector-size support, and `mkntfs` from PATH. It formats temporary 64 MiB images at 512 and 4096 bytes per sector, erases the primary records, compares the restored bytes to the originals and lists the repaired volumes.

```sh
cargo test --no-default-features --test boot native_formatters -- --ignored
cargo test --no-default-features --test boot native_fat32_fsinfo -- --ignored
```
