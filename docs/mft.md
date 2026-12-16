# Check the NTFS master file table and repair a copy

Supply `--length BYTES` to `check-mft` and `repair-mft` to bound metadata reads and repairs to the selected partition. A repair still copies the entire image so surrounding partitions remain intact.

NTFS stores the beginning of its master file table (`$MFT`) in a second location called `$MFTMirr`. This mirror normally covers only four records. It can help restore access to the filesystem after damage to those records. It cannot restore the rest of a lost table. Try [read-only file recovery](ntfs.md) first. The listing engine can sometimes use the mirror directly.

## Inspect the source

Call `rescue::ntfs::check_mft(image, base, cancel)` with a stable source image, the absolute byte offset of the NTFS boot sector and a shared `&Cancel` token. Use zero for a standalone volume. The reader derives the sector size and the volume end from the boot parameters. An invalid volume offset, missing final sector, inconsistent boot headers, read error or cancellation stops the check.

The returned `MftReport` gives the absolute byte offsets of the primary and mirror, the FILE record size, the number of mirrored bytes, the zero-based record numbers that differ and the first validation error for each failed trial. A missing error means the trial passed the selected checks. The serialized status identifies the allowed action.

| Status | Interpretation |
| --- | --- |
| `matching` | The prefixes are byte-identical and passed validation. No repair is needed. |
| `repair_primary` | The mirror can replace the damaged beginning of the primary table. |
| `repair_mirror` | The primary table can replace the damaged mirror. |
| `ambiguous` | At least one differing record has competing evidence. The engine will leave both copies alone. |
| `both_invalid` | Neither complete prefix passed validation. This includes identical damaged copies and failures in shared metadata. |

## Create a repaired image

Only the two repair statuses permit `rescue::ntfs::repair_mft(image, destination, base, cancel)`. Supply a **new path** on separate storage with space for the entire raw image. An EWF source also produces a raw output. The repair repeats the check on its own read-only source handle. It copies all media bytes, including other partitions and trailing data, to a private temporary file in the destination directory. Before patching it verifies the copied target against the failed trial.

The engine replaces one prefix, syncs the staged file and reopens the volume through the same checker. Both prefixes must match each other and the original donor at the expected offsets. Publication checks source metadata and cancellation and refuses to replace an existing path. The returned report describes the **source before repair**. Run the check on the new image to see `matching`.

Keep the original. A size and modification-time check cannot guarantee a stable snapshot while another process writes. Inspect the copy read-only and verify recovered content independently.

## Evidence and limits

The implementation follows the comparison size and read redirection in TestDisk's `src/ntfs_fix.c`. It compares the larger of four FILE records and one cluster. Each trial substitutes one candidate at both physical locations in memory. This also covers the root and allocation records when a large cluster includes them.

* The primary and final backup boot headers must agree on the geometry and identity. The engine checks sector alignment, the optional checksum, volume bounds and disjoint physical ranges. It requires NTFS 3.0 or 3.1, logical sectors of 512 through 4096 bytes, clusters up to 2 MiB and FILE records up to 64 KiB.
* The reader checks FILE update sequence fixups, attribute bounds, system file identities and parent sequence references, the root directory record, and the table and cluster allocation bitmaps. The table and mirror data runs must map their full mirrored spans contiguously at the declared offsets. Checks reject overlaps with the allocation maps, boot data and transaction log.
* A repair needs one complete usable donor and local structural damage to **every** differing target record. A torn record and a separate plausible discrepancy make the result ambiguous. The checker never selects the newer-looking log sequence, merges two damaged copies or provides a force option.

These checks use the Rust metadata reader. They do not traverse every directory index, establish ownership of every cluster, replay the NTFS transaction log, check every user record or prove the donor is current. A valid but unsupported layout may fail validation. See [boot record repair](boot.md) for the separate operation on redundant boot sectors.

## Tests

Run `cargo test --no-default-features --test mft` for portable fixtures. They cover both directions, nonzero volume offsets, torn records, conflicting run maps, overlapping metadata, allocation errors, cancellation and protection of existing destinations.

With `mkntfs`, `ntfscp` and `ntfsls` from NTFS-3G on PATH, run `cargo test --no-default-features --test mft -- --include-ignored`. The additional test formats temporary 32 MiB images with 512-byte and 4096-byte sectors and 4, 8 and 64 KiB clusters. It adds a file, erases each prefix in turn, compares the restored image byte for byte with the undamaged image, checks that the damaged source stayed intact and lists the file with NTFS-3G.
