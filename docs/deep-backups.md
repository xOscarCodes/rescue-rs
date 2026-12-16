# Recovering volume locations from backup metadata

Use `rescue inspect IMAGE --deep` when a partition table or a filesystem's primary record is missing. Choose the disk's logical sector size with `--sector-size` if it differs from 512 bytes. The scan only reads the image. Review the byte ranges and any overlap warnings before extracting a volume.

Each recovered candidate records the **start of the volume** in `offset` and the absolute byte address of the surviving record in `source`. For example, a FAT32 record at byte 1051648 with a 512-byte sector and backup sector number 6 implies a start at byte 1048576. The source reads `FAT32 backup boot sector at byte 1051648`.

| Filesystem | Location and evidence |
| --- | --- |
| FAT32 | Subtract the backup sector number in the BPB, scaled by the BPB's bytes per sector. The copy must lie inside the reserved region. Check FAT capacity, reserved entries and the first root link in every active FAT. |
| exFAT | Subtract 12 logical sectors. Check the complete 12-sector boot region, including its checksum, then check the FAT and first root link. TexFAT is excluded. |
| NTFS | Treat the final sector as the backup. Check the volume length, record sizes, MFT and mirror locations. Both locations must contain protected FILE record zero with a plausible mapping for the MFT. |
| HFS, HFS+, HFSX | The alternate header is 1024 bytes before the volume end. For HFS include the area before the first allocation block and the 1024-byte trailer. For HFS+ and HFSX use the allocation block count and size. Check the allocation map and both the catalog and extents trees. |
| ext2, ext3, ext4 | Subtract the group start calculated from the block size, first data block and blocks per group. Check the inode and block counts, group number, sparse-copy placement and any metadata checksum. Skip saturated group numbers of 65535. The source includes the group number. |

The inferred volume must fit the image and start on a disk sector boundary. Nonzero stored partition offsets must agree with embedded boot volumes. A standalone volume at byte zero can retain an old offset. When both forward and backward placement are plausible for a signed boot record, the scan requires independent metadata before reporting a location. It skips repeated copies at an identified start. A surviving table entry with no filesystem gets the filesystem and provenance if the volume fits. Its name and bounds take precedence.

The scan checks ext records in its existing window. For boot records, independent metadata reads stay inside the proposed volume. A limit of 128 placement checks per 4 MiB window bounds the extra reads. Each check reads up to two 64 KiB MFT records or short FAT entries and up to 512 bytes of the original boot sector. An excessive concentration of plausible records stops the scan with an error.

The HFS probe checks 512-byte header positions even on larger sectors. It requires a blank or compatible damaged primary and rejects a header that independently fits both a forward and a backward range. A matching primary and alternate give a single result. The HFS probe allows 128 placement checks per window and 128 KiB of reads per check. It skips unconfirmed positions when fragmented metadata needs more reads. Classic wrappers and extra padding before an alternate can prevent discovery.

A backup can survive reformatting. A result cannot establish which historical layout was current. The checks can miss a volume when its FAT or either MFT copy is damaged. When only the primary boot record is lost, try [browsing from a validated backup](fs-backup.md). See [boot record repair](boot.md), [HFS header repair](hfs-repair.md) and [ext superblock search](ext-search.md) for follow-up operations.

## Verification

Run `cargo test --no-default-features --test boot --test ext_search --test hfs_repair` for fixtures covering padded images, exact ends, truncation, table bounds, additional copies, invalid metadata, a checksum across a scan window and the boot-probe limit.

A separate local comparison embedded generated volumes at 1 MiB with room for an extra volume after each. For FAT32 and NTFS the primary sector was removed. For nine ext images only one backup superblock was retained. TestDisk 7.3-WIP's `recover_FAT` and `recover_NTFS` with the backup flag and `recover_EXT2` received the copy's byte offset. Rust and C agreed on all eleven starts and lengths. The ext cases included 1, 2, 4 and 64 KiB blocks, dense and sparse layouts, sparse_super2 and bigalloc. A generated exFAT image with the primary region removed also produced its expected start and length. The C comparison used standard 512-byte sectors and FAT32 sector 6. The Rust probe also follows nonstandard FAT32 backup indices and uses the filesystem sector size.

The same comparison used the synthetic classic HFS, HFS+ and HFSX fixtures from `tests/hfs_repair.rs` with the primary header removed. With 512-byte sectors, `recover_HFS` and `recover_HFSP` in backup mode agreed with Rust on all three 1 MiB starts and 256 KiB lengths. Rust also found each range using 4096-byte sectors.
