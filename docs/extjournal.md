# Replay an ext3 or ext4 journal to a copy

Use this operation on a stable image after an unclean shutdown. It applies committed updates to **a new raw copy of the entire disk**. Ordinary listing, carving and file export read the image as it stands. Keep both versions for comparison. A committed deletion can remove evidence still visible in the original.

For an internal journal on a filesystem starting at byte 1,048,576, run

```sh
rescue replay-journal disk.img --offset 1048576 -o replayed.img
```

Use offset zero for a standalone filesystem. Choose a new path on separate storage and allow enough space for the full logical disk. Supported EWF disk images are decoded to raw disk bytes. The Rust entry point is `rescue::ext::replay_journal(image, destination, base, cancel)`, where `base` is the absolute byte offset.

## Use a separate journal image

If the filesystem uses an external journal, supply its **matching, single-user raw journal image** from the same snapshot. Capture the entire `journal_dev` volume, including its own ext superblock. The offset applies only to the filesystem in the disk image.

```sh
rescue --json replay-journal disk.img --offset 1048576 --external-journal journal.img -o replayed.img
rescue fs-list replayed.img --offset 1048576
```

Both `rescue::ext` and `rescue::filesystem` expose `replay_external_journal(image, journal, destination, base, cancel)`. The reader opens the supplied regular files read-only and never uses a recorded device number to locate another input. Both originals stay unchanged.

**Inspect the resulting copy with read-only tools such as `fs-list` and `fs-recover`.** The copy retains its external journal UUID and device fields. Successful replay clears `needs_recovery` on that copy. The external log itself remains active if it was active on input. Do not mount the copy or reattach the original journal. The operation does not create a synchronized pair for normal filesystem use.

### How Rescue checks the pair

* The filesystem must have journaling enabled, no internal journal inode and distinct, nonzero filesystem and journal UUIDs. The journal UUID must match both the external ext header and the JBD2 superblock.
* The separate image must start at byte zero and match its declared length in complete filesystem blocks. Rescue checks the `journal_dev` feature, optional `metadata_csum`, block size, first data block and log bounds. A 1 KiB block size places the JBD2 superblock at block 2 and the first log record at block 3. Larger blocks use blocks 1 and 2 respectively.
* A version 2 JBD superblock must register exactly one user, the filesystem UUID, with no other populated user slots. The first tag of each descriptor must carry a UUID field. An explicit UUID must match the owner or journal. Rescue also accepts the zero tag UUID emitted by `debugfs` after verifying the registered user.
* Matching UUIDs cannot establish whether two captures were made at the same time. A stale journal from the same filesystem can contain valid checksums and obsolete updates.

## Read the report

| Field | Meaning |
| --- | --- |
| `transactions` | Consecutive committed transactions accepted from the active log |
| `blocks` | Distinct filesystem blocks after removing revoked and superseded writes, excluding final header maintenance |
| `revokes` | Revoke entries in accepted transactions, even when a target had no pending write |
| `incomplete_tail` | A transaction began without a matching commit before the end of the log. Its writes and revocations were discarded |
| `block_size` | Filesystem and journal block size in bytes |
| `first_sequence` | Starting transaction ID from the journal superblock |
| `external_journal` | True for replay from a separate image. Omitted from JSON for internal journals |

An empty journal on an already clean volume yields an identical logical copy and zero transactions. A dirty volume with no committed entries can still require header maintenance.

## What changes

For internal journals, Rescue finds the journal inode through the primary ext superblock. It checks allocation, indirect pointers or the extent tree and rejects missing, overlapping or unwritten ranges.

For either journal location, replay follows the log's start pointer and transaction sequence through at most one circuit. Both the physical ring and 32-bit sequence numbers can wrap. A nonzero journal start must point to a record with the expected magic and transaction ID. A mismatch there stops publication. Later unwritten slots and stale transactions end the scan. For v2/v3 checksums, Rescue verifies a recognizable control record with mismatched magic or sequence before accepting that boundary.

The engine handles 32-bit and 64-bit block numbers, escaped magic words, unchecksummed JBD, JBD2 v1 transaction CRC32 and v2/v3 CRC32C formats. Checksummed journals validate the applicable superblock, descriptor, data, revoke and commit checksums. Each transaction requires a matching commit. A revoke cancels writes in its own and all earlier transactions. A later committed transaction may write the block again. Targets must be within the selected filesystem and outside any internal journal data and mapping blocks.

Rescue applies the last surviving version of each block to the staged copy. For external logs, Rescue compares the SHA-256 of each payload with the value recorded during the scan before writing it. On a volume requiring recovery, Rescue clears the primary superblock's `needs_recovery` bit and updates its checksum where applicable. For internal journals only, it also resets the log start and advances the transaction ID past the possible incomplete tail on the copy. Old log payloads remain in place.

Rescue reopens the staged filesystem and checks the journal mapping or external identity. It syncs the copy and rechecks input sizes and modification times before publishing the destination without replacing an existing path. Cancellation or a validation failure discards the staged copy. These checks cannot freeze changing inputs.

## Limits

* Replay does not run a filesystem consistency check, process orphan inodes, reconstruct missing logs, recover old unlinked files or guarantee file content integrity. Most ext journals contain metadata only.
* Shared journals, bare external JBD streams, embedded or containerized external journals, ext4 fast commits, unsupported flags such as deleted tags, layout changes such as online resize, and the [ext reader's unsupported layouts](ext.md) are excluded. An active journal conflicts with a cleared recovery flag. Ambiguous layouts, malformed controls, failed checksums on committed data, invalid commits and recorded journal I/O errors stop publication. Unchecksummed logs have only structural checks for on-disk corruption.
* The [ext reader's bounds](ext.md) apply to journal mapping. A scan permits up to 1,048,576 log blocks and individual revoke entries combined. The reader also bounds metadata and journal block I/O, including rereads during replay, to its 32 GiB work budget.

## Verification

Run `cargo test --no-default-features --test extjournal` for portable fixtures covering embedded filesystem images, EWF decoding, sequence wrap, indirect blocks, revocation, torn transactions, external identity and geometry checks, and output safety.

The optional comparison uses `mke2fs`, `debugfs` and `e2fsck` on temporary regular files across six internal and six external configurations. For external cases, `mke2fs -O journal_dev` creates the journal volume. The test fills in the UUID link and single-user registration because `mke2fs -J device=` requires a block device. Then `debugfs` writes the transactions, including an incomplete final write and revoke in each external case. The test compares the replayed disk against `e2fsck -E journal_only` on copies, using `-j` for external journals. It checks the primary ext superblock separately because e2fsck can update write counters and timestamps.

```sh
cargo test --no-default-features --test extjournal native_journals -- --ignored
```
