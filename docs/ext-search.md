# Find ext superblocks and select block groups

Use a stable raw image or supported EWF set. The offset is the start of the ext volume in **absolute bytes**. Supply the same offset to each command. These operations read the image without mounting, repairing or replaying it.

## Find primary and backup copies

```sh
rescue ext-superblocks image.raw --offset 1048576 --length 73400320
```

`ext::superblocks` checks the primary at byte 1024 within the volume. If it passes validation, the reader probes the backup locations implied by its geometry. Dense filesystems can hold a copy in every group. Traditional sparse filesystems use group 1 and powers of 3, 5 and 7. The `sparse_super2` layout names up to two backup groups explicitly.

If the primary fails validation, the reader probes common backup positions for block sizes from 1 through 64 KiB. It then checks 1 KiB boundaries for custom group sizes and layouts if necessary. This can read the entire window. The optional length bounds the window, which must contain the advertised volume. By default the window extends to the end of the image.

The first valid copy establishes the UUID, geometry, checksum mode and backup layout for this search. Each returned copy must match that set, name the correct group and occupy the expected physical position. Where metadata checksums are enabled, every returned copy must pass CRC32C. A false `checksum_verified` means the layout provides no superblock checksum. The reported filesystem family is inferred from feature flags. The label is sanitized for display.

`offset` gives the absolute address of the record. `block` is the containing block relative to the volume. A 4 KiB filesystem has its primary at byte 1024 in block 0. Backups begin at group boundaries. No result means no qualifying copy was found in the window. Even a valid checksum can describe old geometry from a previous format or resize. Discovery leaves the primary unchanged and does not substitute a backup for [ext file browsing](ext.md).

## Select groups for carving

```sh
rescue ext-ranges image.raw --offset 1048576 --ext-group 0,3 --ext-inode 1992,1993
rescue scan image.raw --offset 1048576 --ext-group 0,3 --formats jpg,png
rescue recover image.raw --offset 1048576 --ext-inode 1993 --output saved
```

Use a new destination on separate storage. `ext::target_ranges` requires a valid primary superblock. Group numbers start at zero. Inode numbers start at one. With 1,992 inodes per group, inode 1,992 belongs to group 0 and inode 1,993 belongs to group 1. The calculation uses integer division of `inode - 1` by the inode count per group.

The selected groups form a sorted union. Repeated selections count once, adjacent groups merge, and the final group ends at the declared volume boundary. The first group starts at the recorded first data block. This generally skips 1024 bytes on 1 KiB volumes. Output offsets and lengths are in bytes.

An inode selection covers its whole logical block group. Data blocks and even the physical inode table can reside in other groups. Use `fs-recover` for a particular file with a surviving mapping. Group geometry also works on bigalloc layouts even though the file and free-space readers have narrower [layout support](ext.md).

## Limits and checks

The reader accepts up to 262,144 group and inode selections combined, and up to 262,144 groups on dense superblock searches. Geometry checks do not validate group descriptors or the rest of the filesystem.

Run `cargo test --no-default-features --test ext_search` for portable fixtures. An additional comparison with `mke2fs` and `dumpe2fs` 1.47.2 covered nine generated ext2, ext3 and ext4 images using 1, 2, 4 and 64 KiB blocks. All 49 superblock locations and 174 group ranges matched. Separate fixtures retaining only the backup records yielded all 40 backups. Hashes of the generated source images stayed unchanged.
