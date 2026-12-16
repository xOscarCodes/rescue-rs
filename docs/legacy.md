# Inspect additional disk layouts and filesystems

Run these commands against a stable disk image. Supply the original logical sector size in bytes. Inspection opens the source read-only.

```sh
rescue inspect disk.img --sector-size 512
rescue inspect disk.img --sector-size 512 --deep
```

The first command reads partition tables and checks known metadata locations within each partition, including the tail positions used by Linux software RAID. The second also tests every logical sector as a possible volume start. A standalone filesystem image may have an `unknown` partition scheme and a valid candidate at offset 0. The library entry point is `rescue::disk::inspect(image, sector_size, deep, cancel)`.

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
| FATX, WBFS, ReFS, BeFS | Boot record or superblock with format-specific magic and size fields. |
| cramfs | Superblock at byte 0, or byte 512 when the root directory offset confirms standard boot padding. |
| F2FS, JFS, ReiserFS | Superblocks at 1 KiB, 32 KiB and 64 KiB respectively. ReiserFS detection covers the version 3 family. |
| Reiser4 | Master block at 64 KiB with a 4096-byte block size. The next block supplies the format 4.0 block count, free count and root location. |
| UFS1, UFS2 | Big- or little-endian superblocks including fragment geometry. UFS1 uses 8 KiB. UFS2 must record its own location at 8 or 64 KiB. The name is the recorded mount point. |
| Linux swap | Version 1 header, last page number and `SWAPSPACE2` marker for 4–64 KiB pages. Version 0 uses `SWAP-SPACE`, a 4 or 8 KiB page and the last usable page in its bitmap. The first byte must reserve page zero and mark at least one usable page. |
| LVM1 | Classic `HM` physical volume header, version 1 or 2. Checks the status flags, group name length, logical volume count and physical extent geometry. |
| LVM2 | Physical volume label in the second 512-byte sector, its checksum and the recorded device size. |
| Linux MD | Checksummed software RAID member metadata for 0.90, 1.0, 1.1 and 1.2. See the placement and length limits below. |
| VMFS | Volume signature at 1 MiB, version 1–20 and a sector-aligned size from the following LVM header. Verify the member boundaries independently for multi-extent datastores. |
| ZFS | Version 1 vdev boot header at 8 KiB. Pools without this optional header are missed. The boot data fields do not give the device length. |
| GFS2 | Big-endian superblock at 64 KiB with metadata type, format, multihost format and consistent block size and shift. The name comes from the lock table. |
| HPFS | IBM boot record, valid sector geometry and either the HPFS type string or superblock magic at 8 KiB. |
| OS/2 Boot Manager | Boot signature and padded `FAT` marker at byte 54 after checking for ordinary FAT volumes. Treat this weak marker as provisional. |
| NetWare | `Nw_PaRtItIoN` marker at byte 1 and a nonzero sector count at byte 20. NetWare and LVM1 lengths use the supplied logical sector size. |
| SysV4 | Release 4 superblock at 512 bytes in either byte order. The zone count, first data zone, free counts and block size code must agree. |
| ISO9660 | Primary descriptor at 32 KiB with consistent little- and big-endian sizes. |

**A deep result with kind `header` covers only metadata.** LUKS1 ends at the recorded payload offset and LUKS2 covers the primary metadata area. FATX covers 4096 bytes, ZFS covers 16 KiB, GFS2 ends after the superblock and OS/2 Boot Manager covers one boot sector. These results carry warnings because the full volume size is unknown. Establish the full extent independently before exporting.

## Interpreting Linux RAID results

Each Linux MD result describes one component. MD sector fields use 512 bytes even on a disk with larger logical sectors. The reader checks the checksum of the entire 4096-byte version 0.90 block or the version 1 header and device role array. The latter can contain at most 1920 entries.

| Metadata | Position and inferred range without a partition table |
| --- | --- |
| 0.90 | The label starts 64 KiB before the member end rounded down to 64 KiB. The scan assumes the recorded usable space ends at the label. An oversized member can therefore appear to start too late. |
| 1.0 | The label starts 8 KiB before the member end rounded down to 4 KiB. The recorded superblock offset locates the start. The inferred range omits any trailing alignment padding. |
| 1.1, 1.2 | The label is at byte 0 or 4096 respectively. The inferred range ends at the recorded data offset plus the available data size. |

When a partition contains both an MD label and a mirrored filesystem at the same start, the table entry identifies the MD member. Without a table the deep scan can report both ranges and warns about overlap. Do not concatenate or mount recovered components based on these results alone.

## Limits and verification

These probes identify metadata. They do not unlock encrypted data, assemble multiple devices, validate every filesystem structure or add new partition types to `rebuild`. A scan suppresses common secondary copies when a matching primary has already been found. For FAT32, exFAT, NTFS, HFS-family and ext volumes, the scan can [infer starts from backup records](deep-backups.md). Other surviving copies without their primaries can still produce misleading offsets. Check ranges, table types and warnings before exporting.

Inspection limits an Apple partition map and the combined deep results to 4096 entries. A deep scan uses a 4 MiB window with 68.5 KiB of lookahead so superblocks can straddle a boundary. It calculates member starts from VMFS and MD metadata as the scan reaches it, without seeking to untrusted offsets. APFS, LUKS2, Btrfs and MD checksums share a work limit with legacy swap bitmap scans. Exceeding four times the window's input bytes causes an explicit error.

Run the portable fixture tests and existing disk regressions with the following command.

```sh
cargo test --no-default-features --lib --test disk --test legacy --test more_disk
```
