# Rebuild a DOS partition table with logical volumes

Use `rescue inspect disk.img --deep` to review possible volume starts and lengths. Check for stale, overlapping or nested signatures. Specify the **absolute byte offset of every volume you want to keep in the table**, including intact volumes. A rebuild replaces the entire partition list in a new raw copy. It never writes the source. Choose a new destination with space for the entire image.

## Choose the layout

The following example uses the five FAT12 volumes in the native interoperability test. The first two are primary partitions. The first is active, the second has the hidden FAT12 type and the last three are logical partitions. Replace the values with the verified offsets and sector size for your image.

```sh
rescue rebuild disk.img --scheme mbr --sector-size 512 \
  --volumes 1048576,4194304,7340032,10485760,13631488 \
  --logical 7340032,10485760,13631488 \
  --active 1048576 --mbr-type 4194304:11 -o restored.img
rescue inspect restored.img --sector-size 512
```

| Option | Meaning |
| --- | --- |
| `--volumes` | Comma-separated byte offsets of the selected data volumes. The engine sorts them by disk position. |
| `--logical` | Subset of those offsets to put inside one extended partition. Omit this option for an all-primary table. |
| `--active` | Byte offset of one selected primary to mark active. By default none are active. |
| `--mbr-type OFFSET:HEX` | Override the selected volume's one-byte hexadecimal type. The override changes a table field only. It cannot convert a filesystem or change its size. |

For Rust callers, pass a slice of `disk::MbrPartition { offset, logical, kind, active }` to `disk::rebuild_mbr(image, destination, sector, volumes, cancel)`. Use `kind: None` for automatic selection. The original `disk::rebuild` API still treats all MBR selections as primaries.

## Check types and placement

Automatic types are `01` for FAT12, `0e` for FAT16, `0c` for FAT32, `07` for NTFS or exFAT and `83` for ext2/3/4 or XFS. The engine still requires a supported filesystem and an in-bounds length when you override a type. It reserves `00`, `05`, `0f`, `85` and `ee` for empty, extended or protective records. A type that disagrees with the filesystem can prevent other tools from recognizing the partition.

MBR allows four primary slots. Logical volumes consume one slot collectively, leaving at most three primaries. The reader and writer support up to 512 logical volumes, though individual operating systems may support fewer. The engine never promotes a fifth primary automatically. Logical volumes must be consecutive in disk order, with no intervening selected primary. The ranges must be disjoint and fit the image and the 32-bit sector address space. A validated GPT blocks MBR reconstruction.

Each logical volume needs the **immediately preceding sector** for its extended boot record (EBR). That sector must be outside all selected volumes, outside surviving partition extents and distinct from sector zero. It must be filled with zeros or 0xff, or contain a recognizable EBR describing the same volume range. These checks cannot establish that every unclaimed sector is expendable.

The writer creates an extended LBA container of type `0f` from the first EBR through the end of the final logical volume. Each EBR data entry is relative to its own sector. Each type `05` link points to the next EBR relative to the first EBR, following TestDisk's `write_all_log_i386`. CHS fields use translated geometry of 255 heads and 63 sectors per track and saturate for large addresses. Sizes and placement come from LBAs.

## Verify the result

Only bytes 446 through 511 of sector zero and of each selected EBR can change. Existing boot code, disk identifiers, larger sector tails and volume data stay in place. Old EBRs outside the new chain can remain on disk. An active flag cannot replace missing loader code. Do not boot untrusted recovery images.

Before publication, the engine compares the staged table bytes and inspects the new image again. It checks every selected offset, length, type, primary or logical status and filesystem identification. It refuses existing destinations, checks for cancellation and checks source metadata before publication. Use a stable image and verify recovered content independently.

Run `cargo test --no-default-features --test mbr` for portable tests across 512, 1024, 2048 and 4096-byte sectors. Add `-- --include-ignored` with `mkfs.fat`, `testdisk` and `sfdisk` supporting `--sector-size` on PATH to check C TestDisk listings, sfdisk JSON and verification, and a separate 4 KiB-sector layout.

## Rebuild when the primary volume header is lost

Deep inspection can locate a FAT32, exFAT or NTFS backup boot sector or an ext2/3/4 alternate superblock. Review both the inferred volume start and the absolute position of the backup. In this FAT32 example the volume starts at 1 MiB and the backup occupies sector six within the volume. Use your own offsets.

```sh
rescue inspect disk.img --deep
rescue rebuild disk.img --scheme gpt --volumes 1048576 \
  --backup-record 1051648 -o with-table.img
rescue inspect with-table.img --deep
```

Both `--scheme mbr` and `--scheme gpt` accept `--backup-record`. For multiple damaged volumes use a comma-separated list of absolute byte offsets. Include healthy starts in `--volumes` only. Rescue derives the volume start, size and type again for each record, requires exactly one matching selected start, and checks the evidence again on the staged copy. It refuses a conflicting primary, an unmatched or duplicate backup, or an overlapping or out-of-bounds extent. Do not use this option to override a recognizable primary. The Rust entry point is `disk::rebuild_with_backups`.

The output still has the original boot damage. Use read-only backup access or perform a separate filesystem repair on a new copy. Deep search can find remnants from prior layouts. Independently verify the expected files before trusting any reconstruction.

When a single GPT copy survives, `repair-gpt` requires a version 1.0 header with at least 16,384 bytes of partition entries. Inspection warns on unrecognized revisions and undersized arrays even if both checksums match.
