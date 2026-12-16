# Read-only Linux ext2, ext3 and ext4 recovery

Use an unchanged, seekable image. All entry points in `rescue::ext` take the volume's absolute **byte** offset. A standalone filesystem normally starts at zero. An image of a whole disk needs the partition's starting byte offset.

* `list(image, base, cancel, visit)` walks live directories from inode 2 and scans initialized inode tables for deleted regular files. Hard links share a numeric inode ID. Display names use lossy UTF-8 and replace control characters. The root itself is omitted.
* `recover(image, base, id, destination, cancel)` reopens and checks the inode, writes the exact logical file length to a private temporary file beside the destination, syncs it, checks the source metadata and publishes without overwriting. It returns lowercase SHA-256 including zero-filled regions. Choose a new destination on separate storage. Never construct an output path from an image label.
* `free_ranges(image, base, cancel, visit)` emits ascending contiguous runs as absolute byte offsets and byte lengths, including free blocks in partially filled final groups. It excludes fixed metadata and uses the logical bitmap for groups marked uninitialized by checksummed descriptors. A callback error stops the scan.

Listing and free-space callbacks stream before the final source check. Discard partial results after any scan error. Size and modification-time checks can detect some changes, but they cannot freeze the source. An inode number is meaningful only within the same unchanged volume.

## What can be recovered

The reader supports revision 0 and 1 superblocks, 1–64 KiB blocks, 32- and 64-byte group descriptors, flexible and distributed block groups, legacy and file-type directory entries, linear scans of indexed directory leaves, and inline directories. It reads all twelve direct pointers, single through triple indirection, extent trees up to depth five, inline data including an in-inode `system.data` continuation, and fragmented files. Holes and unwritten extents read as zeros.

When enabled, the reader checks the superblock, group descriptors, accessed bitmaps, inodes, external extent blocks and directory leaves using ext4 CRC32C. It supports both UUID-derived and explicit checksum seeds, plus legacy CRC16 group descriptors. It ignores the directory hash index and reads leaves directly. File data generally has no stored checksum. The exported digest records what was copied.

A deleted candidate must have a free inode bit, no links and a deletion timestamp. Names taken from directory slack are hints and may be stale. Unnamed candidates appear under the synthetic label `/#deleted/<inode>`. The first surviving deleted name wins. Stale directory records never bind to allocated inodes.

`recoverable` means a regular file passed the reader's structural and allocation checks. A deleted file needs a surviving length and inline data or a usable block map. For mapped deletions, data and tree blocks must still be free and the allocation count must agree with the inode. The reader rejects reuse, out-of-range addresses, fixed filesystem metadata, cycles and overlapping allocations within a file. Free blocks may already contain unrelated bytes, especially after subsequent deletions or discard. Verify recovered data independently.

## Limits

* Modern Linux ext3/ext4 commonly clears file mappings or sizes on unlink. This reader cannot reconstruct erased metadata. Listing and export use the on-disk state, which may be inconsistent after an unclean shutdown. For ext3 or ext4 you can [replay an internal or single-user external journal to a separate whole-image copy](extjournal.md). The reader never substitutes a backup superblock or repairs the source. The bitmap does not prove exclusive ownership across all inodes.
* Bigalloc, compressed layouts and unknown incompatible features are unsupported. No decryption, symlink following, special-file export, deleted directory traversal, ownership restoration, external xattr restoration or fs-verity authentication is performed. Encrypted subtrees are skipped.
* Structural directory or volume failures can stop traversal. Individual files with bad or unsupported maps can be listed as unrecoverable. Empty deleted inodes are never exported.
* Bounds include 262,144 groups, a 64 GiB logical file size, 512 MiB per directory, 65,536 mapping nodes and 262,144 stored allocation ranges or data runs per inode. Listing allows two million entry attempts, paths up to 4,096 bytes and 128 MiB of combined display paths. Scans also bound metadata reads and map work with a shared 32 GiB budget. The whole inode table scan can take time on large volumes.

Run `cargo test --no-default-features --lib ext::tests` for portable fixtures. They use a nonzero volume base and cover nested and deleted files, fragmentation across groups, indirect addressing, extents, inline attributes, sparse and unwritten data, checksums, bitmap reuse, corrupt structures, free runs, cancellation and no-clobber output.
