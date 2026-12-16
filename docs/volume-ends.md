# Structural ends for volumes and databases

After the extended catalog accepts a header, these checks can replace a length
estimate with a structural result. An unsupported layout, conflicting metadata
or a length outside the candidate range leaves the original estimate in place.
All offsets are relative to the candidate. Read failures and cancellation
propagate through the normal scanner path.

A structural end covers the content described by the format. Unreferenced
padding, preallocated space and abandoned trailing blocks may be absent from
the recovered file. Damage or stale metadata can still misstate a length.
The checks do not establish database consistency or verify payload checksums.

| Catalog key | Evidence used for a structural result |
| --- | --- |
| `reg` | For a primary Windows NT hive, matching sequence numbers, the base-block XOR checksum, a root key cell, and a contiguous sequence of up to 65,536 `hbin` records covering the declared bin area. Windows 9x uses the number, indices and sizes of `RGDB` blocks. |
| `ibd` | The InnoDB page count for 16 KiB tablespaces with flags 0, 0x21 or MariaDB 0x15. The first four pages must agree on space identity, page numbers, types and the repeated portion of each log sequence number. |
| `myi` | A closed, non-crashed MyISAM index with consistent state and base record lengths, key start and key file length. The FRM variant requires a single form with matching offsets and equal reserved and written sizes. |
| `sparseimage` | A version 2 `encrcdsa` header with aligned data offset and payload size in whole 4 KiB encryption blocks. The recovered image remains encrypted. |
| `xfs` | One allocation group free-space header sector. A unique matching inode header at the next sector boundary confirms the sector size, group number and group length. This recovers a metadata record only. |
| `hds` | Legacy Parallels `WithoutFreeSpace` images with a sector-based allocation table. The referenced physical blocks must be contiguous from the data start. Open images and format extensions remain estimates. |
| `vmdk` | A COWD next-free sector matching the highest referenced end, with non-overlapping data and table allocations within the declared geometry, or an uncompressed KDMV layout with consecutive redundant directories, matching grain tables and packed physical grains. |
| `cow` | QCOW2 versions 2 and 3 with 4–128 KiB clusters, one refcount table cluster, one refcount block and one L1 cluster. Each physical cluster must be claimed exactly once and match a 16-bit refcount. The last cluster must hold data. |

The sparse disk probes use virtual capacity to check table geometry only.
The HDS and VMDK checks allow up to 1,048,576 block or grain entries. QCOW2
limits L2 tables to 4 MiB total and excludes backing files, compressed clusters,
snapshots, encryption and shared allocations. Even a valid empty QCOW2 image
may end partway through an allocated metadata cluster, so it stays estimated.

Run `cargo test --lib --no-default-features boundaries::volumes` for generated
fixtures covering trailing bytes, truncation, contradictory metadata and
cancellation.
