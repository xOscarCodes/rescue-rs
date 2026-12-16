# FAT and exFAT recovery

The `fatvol` library module works on a stable raw image. Pass the volume's starting byte offset as `base`, using zero for an unpartitioned volume.

- `list(image, base, cancel, visit)` walks directories depth first. Each `Entry` has an absolute image byte offset as its `id`. This identifies the FAT short record or exFAT primary record. Paths begin with a slash and are display hints. Keep the image unchanged between listing and export.
- `recover(image, base, id, destination, cancel)` reopens the image, finds the record through the directory tree and validates its allocation. It exports one file to a caller-selected new path and returns the lowercase SHA-256 digest. The reader uses a private temporary file in the destination directory, synchronizes it, checks the source snapshot and publishes without overwriting. The digest describes the exported bytes. Compare against an independent hash when available.
- `free_ranges(image, base, cancel, visit)` reports contiguous free clusters as absolute byte offsets and byte lengths, in ascending order. It uses the allocation tables, excludes disputed FAT entries and omits directory and file slack in allocated clusters. The callback may return an I/O error to stop scanning.

A successful listing can include files whose chains are damaged. Only files with a complete allocation plan have `recoverable = true`. Directories have `recoverable = false`. If the operation returns an error, discard partial results. The snapshot detects changes to file size or modification time. It cannot prevent concurrent modifications.

## Allocation and names

FAT12 and FAT16 use a fixed root directory. FAT32 uses the root chain. The reader follows fragmented chains for live files and directories, checks mirrored FAT links for agreement and honors the selected FAT on volumes with mirroring disabled. It decodes UTF-16 VFAT names across cluster boundaries, checks live sequence numbers and checksums, and falls back to the short name using CP437 and case flags. Other OEM code pages may display incorrectly.

exFAT uses the selected FAT and allocation bitmap, including fragmented bitmap storage. It verifies file entry set checksums, decodes UTF-16 names, follows fragmented FAT chains and reads contiguous NoFatChain streams without interpreting stale links. Logical bytes after ValidDataLength read as zero. Each export stops at the declared file length.

## Deleted entries and limitations

Treat every deleted result as an estimate. The reader checks every candidate cluster against the active allocation metadata. Reuse followed by another deletion, erasure, discard operations and damaged metadata can all produce wrong bytes despite a free allocation.

- Classic FAT deletion generally clears the chain. The reader accepts a contiguous estimate only when every required cluster is free in every enabled FAT. It uses an underscore for a missing short-name initial. Deleted long names lack reliable sequence numbers and may be incomplete. A deleted directory with matching dot records can expose children from its first free cluster only.
- On exFAT, deleted files can retain fragmented links. All required clusters must be free in the active bitmap. A NoFatChain stream uses its contiguous allocation. If the chain has been erased, a contiguous estimate requires all its links to be zero. The reader restores the entry set's InUse bits only in memory for checksum validation.
- Descendants of deleted directories inherit deleted status. The reader skips malformed exFAT record sets and does not descend through invalid or repeated directory chains. It stops at directory end markers. Unreferenced files and orphaned directories require other methods.
- This is a read-only reader. It does not perform filesystem repair, compare backup boot regions, validate the exFAT boot checksum, replay TexFAT transactions, validate name hashes or perform a global cross-link audit. Allocation scans depend on accurate volume metadata.

The reader bounds one walk to 64 directory levels including root, 16,384 UTF-8 bytes per path, 256 MiB per cluster-backed directory, 512 MiB of cluster-backed directories in total, 262,144 physical runs per stream and 67,108,864 cluster checks for stream validation. The free-space pass scans the declared cluster count.

## Validation

Run `cargo test --locked --no-default-features --lib fatvol`. The fixtures cover all four formats, nonzero volume offsets, fragmentation, names across nonadjacent clusters, active and mirrored FATs, stale links, fragmented allocation bitmaps, deleted directories, zero-filled tails, source changes, output collisions, cancellation and corrupt metadata.

Separate Linux checks used newly formatted FAT12, FAT16 and FAT32 images created with dosfstools 4.2 and populated with mtools 4.0.48. A 64 MiB exFAT image formatted with exfatprogs 1.2.9 was populated by writing test entries and clusters directly. `fsck.exfat -n` reported it clean. The nested live file and deleted file from each of the four images matched the generated originals byte for byte. These controlled fixtures do not measure success rates on damaged media.
