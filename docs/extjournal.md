# Replay an internal ext3 or ext4 journal

Use this operation on an unchanged image after an unclean shutdown. It applies the filesystem's committed journal updates to **a new raw copy of the entire disk**. Ordinary listing, carving and file export continue to read the original on-disk state. Keep both versions for comparison. A committed deletion can remove evidence still visible in the original.

For a filesystem starting at byte 1,048,576 in a disk image, run

```sh
rescue replay-journal disk.img --offset 1048576 -o replayed.img
```

Use offset zero for a standalone filesystem. Choose a new path on separate storage and allow enough space for the full logical disk. Supported EWF inputs are decoded to raw disk bytes. The library entry point is `rescue::ext::replay_journal(image, destination, base, cancel)`, where `base` is the absolute byte offset.

## Read the report

| Field | Meaning |
| --- | --- |
| `transactions` | Consecutive, committed transactions accepted from the active log |
| `blocks` | Distinct filesystem blocks after removing revoked and superseded writes, excluding the final journal and filesystem header maintenance |
| `revokes` | Revoke entries in accepted transactions, even when the target had no pending write |
| `incomplete_tail` | A transaction began without a matching commit before the end of the log. Its writes and revocations were discarded |
| `block_size` | Filesystem and journal block size in bytes |
| `first_sequence` | Starting transaction ID from the journal superblock |

An empty journal on an already clean volume yields an identical copy and zero transactions. A dirty volume with no committed entries can still require journal header maintenance.

## What changes

The reader finds the internal journal inode through the primary ext superblock. It checks its allocation, indirect pointers or extent tree and rejects missing, overlapping or unwritten ranges. Replay follows the journal's start pointer and transaction sequence through at most one circuit of the log. Both the physical ring and 32-bit sequence numbers can wrap. A nonzero journal start must point to a record with the expected magic and transaction ID. A mismatch there stops publication. Later unwritten slots and stale transactions end the scan. For v2/v3 checksums, the reader verifies a recognizable control record with mismatched magic or sequence before accepting that boundary. A matching commit is required for all descriptors and revokes in that transaction.

The engine handles 32-bit and 64-bit journal block numbers, escaped magic words, unchecksummed JBD, JBD2 v1 transaction CRC32 and v2/v3 CRC32C formats. Checksummed journals validate the applicable superblock, descriptor, data, revoke and commit checksums. A revoke cancels writes in its own and all earlier transactions. A later committed transaction may write the block again. No target may point outside the selected filesystem or into the journal's data or mapping blocks.

On the staged copy, the engine applies the last surviving version of each block. For a volume requiring recovery it resets the log start, advances the transaction ID past the possible incomplete tail, clears the primary superblock's `needs_recovery` bit and updates checksums. Old log payloads remain in place. The engine reopens the staged filesystem and checks the journal mapping before publication. The copy is synced, the input size and modification time are checked and the destination is published without replacing an existing path. These checks cannot freeze a changing source.

## Limits

* This performs journal replay only. It does not run a filesystem consistency check, process orphan inodes, reconstruct missing logs, recover old unlinked files or guarantee file content integrity. Most ext journals contain metadata only. Inspect the result read-only.
* External or shared journals, ext4 fast commits, unsupported flags such as deleted tags, layout changes such as online resize, and the [ext reader's unsupported layouts](ext.md) are excluded. An active journal conflicts with a cleared recovery flag. Ambiguous layouts, malformed controls, failed checksums on committed data, invalid commits and recorded journal I/O errors stop publication. Unchecksummed journals have only structural checks.
* The [ext reader's bounds](ext.md) apply to journal mapping. A scan permits up to 1,048,576 log blocks and individual revoke entries combined. The reader also bounds metadata and journal I/O, including rereads during replay, to its 32 GiB work budget.

## Verification

Run `cargo test --no-default-features --test extjournal` for portable fixtures covering embedded images, EWF decoding, sequence wrap, indirect blocks, revocation, torn transactions and output safety.

The optional comparison uses `mkfs.ext3`, `mkfs.ext4`, `debugfs` and `e2fsck` from e2fsprogs on temporary regular files. It compares replayed data and journal bytes against `e2fsck -E journal_only` across all four checksum modes. The primary ext superblock is checked separately because e2fsck can update write counters and timestamps.

```sh
cargo test --no-default-features --test extjournal native_journals -- --ignored
```
