# Read files using a backup boot record

When a FAT32, exFAT or NTFS volume has lost its primary boot record, use `--use-backup` to list and export files directly from a stable raw image or EWF set. The reader validates the surviving backup and supplies boot bytes in memory. It opens the input read-only and requires no space for a repaired image.

## Select the volume

Start with `rescue inspect disk.img --deep`. Use the volume's **starting byte offset**, even when the report gives a different address for its surviving backup. Check the volume bounds independently. A partition can contain padding after the filesystem.

* `--offset` is the first byte of the volume. Use zero for a standalone volume.
* `--length` is the exact volume length in bytes. Include the final NTFS backup sector. Exclude partition padding and neighboring volumes.
* `--sector-size` is the filesystem's logical sector size in bytes. The default is 512. The other supported sizes are 1024, 2048 and 4096.

The offset and length must be sector-aligned. The selected volume must fit inside the logical image and contain at least 24 sectors. For example, the following commands use a 64 MiB volume beginning 1 MiB into the image. Replace `42` with an ID from your listing or `/Photos` with a displayed path. Choose fresh destinations on separate storage.

```sh
rescue fs-list disk.img --offset 1048576 --use-backup --length 67108864 --sector-size 512
rescue fs-recover disk.img --offset 1048576 --use-backup --length 67108864 --sector-size 512 --id 42 -o saved.bin
rescue fs-copy disk.img --offset 1048576 --use-backup --length 67108864 --sector-size 512 --path /Photos -o saved-photos
rescue verify saved-photos
```

Each command validates the selected backup again. Keep the source and volume arguments unchanged between listing and recovery. File IDs, [copy quotas, naming and verification](fs-copy.md) work as usual. A successful export cannot establish that deleted data survived intact.

## What qualifies

The reader requires a single validated backup and an unusable primary. If a primary still validates, omit `--use-backup`. Competing backups, contradictory volume identities and conflicting filesystem or partition metadata can prevent access. The [boot record checks](boot.md) include the following evidence.

| Format | Backup used | Independent evidence |
| --- | --- | --- |
| FAT32 | A self-identifying copy in the reserved area, usually sector 6 | FAT capacity, reserved entries and first root link |
| exFAT | All 12 sectors starting at sector 12 | Extended signatures, repeated checksums, heap geometry and root link. Only version 1.0 with one FAT is supported. |
| NTFS | The final logical sector | Validated FILE record zero at both the master file table and its mirror, with matching placement |

If the first 31 sectors and any primary pointer fail to locate a valid boot record, read-only access also searches later possible FAT32 backup positions. The 16-bit reserved-sector count bounds the search to the first 65535 sectors. Reading uses 256 KiB windows with at most 128 extra candidate checks. The reader never substitutes FAT32 free-space hints, attempts a journal replay or alters allocation metadata. NTFS streams read original image bytes even if corrupt run mappings point into the primary boot sector.

## Rust library

Construct `rescue::filesystem::Backup { length, sector }` with a byte length of type `u64` and a sector size of type `u32`. The following functions in `rescue::filesystem` take this value immediately after the volume offset.

* `list_with_backup(image, base, backup, cancel, visit)`
* `recover_with_backup(image, base, backup, id, destination, cancel)`
* `copy_with_backup(image, base, backup, destination, options, cancel, visit)`

The copy operation holds the same source handles from validation through publication. The image must remain stable throughout the operation.

Run `cargo test --no-default-features --test fs_backup --test boot` for generated fixtures. With the native formatters on PATH, `cargo test --no-default-features --test boot native_formatters -- --ignored` also tests read-only listing before boot repair at 512 and 4096 bytes per logical sector.
