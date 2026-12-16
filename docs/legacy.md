# Inspect additional disk layouts and filesystems

Run these commands against a stable disk image. Supply the original logical sector size in bytes. Inspection opens the source read-only.

```sh
rescue inspect disk.img --sector-size 512
rescue inspect disk.img --sector-size 512 --deep
```

The first command reads partition tables and probes the start of each partition. The second also tests every logical sector as a possible volume start. A standalone filesystem image may have an `unknown` partition scheme and a valid candidate at offset 0. The library entry point is `rescue::disk::inspect(image, sector_size, deep, cancel)`.

## Partition tables

A valid GPT takes priority. Existing MBR entries or a protective MBR also take precedence over the following labels. The reader checks that the reported partitions fit the image and rejects overlapping entries in these additional layouts. All output offsets and lengths are in bytes.

| Scheme | What the reader uses |
| --- | --- |
| APM | Apple Partition Map records, including map storage and `Apple_Free` space. The driver descriptor can specify 512, 1024, 2048 or 4096-byte blocks. A missing descriptor permits a 512-byte fallback if the map describes itself. |
| Sun | Big-endian SPARC label, cylinder geometry, slice tags and XOR checksum. Whole-disk and unassigned slices are skipped. |
| Solaris VTOC | Little-endian x86 label at byte 512 with both signatures, declared sector size, up to 16 slices and XOR checksum. |
| BSD | Classic disklabels in either byte order, at byte 0, byte 64, byte 512 or logical sector 1. Both magic words and the checksum are checked. Up to 16 entries are supported. Unused entries are skipped. |
| Xbox | Original Xbox marker and a FATX boot record at a standard boundary. The reader assumes the fixed X, Y, Z, C and E layout, ending at the image length. Custom partition extensions can invalidate the assumed ranges. |
| Humax | Word-reversed label and four possible start and length pairs. Confirm each range independently because this label has no checksum. |

Some GNU Parted BSD images have a stale label checksum and a valid DEC Alpha checksum over the first boot block. This fallback requires a little-endian label at byte 64 and produces a warning. BSD and Solaris labels nested inside recognized MBR slices are identified on their parent entry. Deep inspection can also find filesystems inside those slices.

## Volume evidence

The additional readers recognize the following metadata. Each reported length is a hypothesis about the surviving volume. A table entry retains its original partition length, with a warning if the volume metadata claims more space.

| Filesystem or container | Evidence used for discovery |
| --- | --- |
| HFS, HFS+, HFSX | Master directory block or volume header at byte 1024. Allocation geometry, version and free counts must agree. Classic HFS length includes its trailer and can omit padding. |
| APFS | Container superblock with a matching object type, block count and Fletcher checksum over the entire 4–64 KiB block. |
| Btrfs | Primary superblock at 64 KiB, device geometry and CRC32C or SHA-256 checksum. The range describes one device even if the filesystem spans several. |
| LUKS1, LUKS2 | Primary header, UUID and version-specific fields. LUKS2 supports 16, 32 and 64 KiB primary metadata areas with SHA-256 checksums. |
| FATX, WBFS, ReFS, cramfs, BeFS | Boot record or superblock with format-specific magic and size fields. |
| F2FS, JFS, ReiserFS | Superblocks at 1 KiB, 32 KiB and 64 KiB respectively. ReiserFS detection covers the version 3 family. |
| UFS1, UFS2 | Big- or little-endian superblocks at 8 KiB and 64 KiB respectively, including fragment geometry. |
| Linux swap | Version 1 header, last page number and `SWAPSPACE2` marker for 4–64 KiB pages. |
| LVM2 | Physical volume label in the second 512-byte sector, its checksum and the recorded device size. |
| ISO9660 | Primary descriptor at 32 KiB with consistent little- and big-endian sizes. |

**A deep result with kind `header` covers only metadata.** For LUKS1 it ends at the recorded payload offset. For LUKS2 it covers the primary metadata area. For FATX it covers the first 4096 bytes. These results carry warnings because the full volume size is unknown. Exporting the displayed range alone will omit payload data. Establish the full extent independently before attempting recovery.

## Limits and verification

These probes identify metadata. They do not unlock encrypted data, assemble multiple devices, validate every filesystem structure or add new partition types to `rebuild`. A scan suppresses common secondary copies when a matching primary has already been found. A surviving copy without its primary can still produce a misleading offset. Check ranges, table types and warnings before exporting.

Inspection limits an Apple partition map and the combined deep results to 4096 entries. A deep scan uses a 4 MiB window with 68 KiB of lookahead so superblocks can straddle a boundary. Overlapping APFS, LUKS2 or Btrfs checksum probes that exceed four times the window's input bytes cause an explicit error.

Run the portable fixture tests and existing disk regressions with the following command.

```sh
cargo test --no-default-features --lib --test disk --test legacy
```
