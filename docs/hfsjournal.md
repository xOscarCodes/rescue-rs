# Replay an HFS+ or HFSX journal

Use a stable image and a new destination with space for the full logical disk.
The offset is the absolute start of the HFS+ or HFSX volume in bytes. Use zero
for a standalone volume.

```sh
rescue replay-journal disk.img --offset 1048576 -o replayed.img
```

The Rust entry point is `rescue::hfs::replay_journal(image, dest, base, cancel)`.
The source can be raw or a supported EWF evidence set. The result is a raw copy
of the entire disk, including the prefix and any volumes after the selected one.
Use the same offset on that copy when [browsing or recovering files](hfs.md).

Replay checks the active log before copying, then checks it again as it applies
the updates to a temporary file. Later records take priority over earlier
writes to the same bytes. Once those writes are synced, the copy's journal
start advances to its end and the journal header checksum is recomputed.
An empty journal produces a byte-identical logical copy. Cancellation, a
detected source change, or an invalid transaction aborts publication. Existing
files, including the input, are never replaced.

## Reading the report

- `transactions` counts complete transactions. A transaction may span several block lists.
- `blocks` counts applied records, including repeated targets. `bytes` sums their lengths.
- `skipped_blocks` counts killed records, whose sector number is all ones.
- `unchecked_blocks` counts applied records without a payload checksum. These updates can contain undetected damage.

## Scope and validation

The primary volume header must identify a journaled HFS+ v4 or HFSX v5 volume.
The journal info block must describe a single initialized internal journal.
The catalog and allocation bitmap may be unreadable before replay. External,
uninitialized, and old `JHDR` journals are unsupported.

Both byte orders of `JNLx` are accepted. The journal size must agree with its
info block and fit within 1 GiB. Block-list headers are limited to 1 MiB.
The journal sector size must be a power of two from 512 bytes through the
volume allocation size. Sector numbers use the journal sector size. Cursor
positions and payload sizes use 512-byte alignment. Lists and payloads can
wrap around the end of the ring. Only the interval from the recorded start
to the recorded end is read as committed data.

The implementation checks the 44-byte journal header prefix and the first
32 bytes of each block list in storage byte order with the checksum field
cleared. Slot zero counts toward the list count. Classic lists use its
`next` word to signal continuation. Modern lists use the first-list flag
and transaction sequence numbers. When a list requests payload checksums,
every live record must match, even when the stored checksum is zero.
Replay rejects inconsistent lengths, missing continuations, unknown flags,
out-of-volume writes, writes into the log or its info block, and changes
to volume geometry or journal location.

These checksums are weak and do not cover every descriptor. Replay cannot
prove that a destination sector is correct, repair unrelated filesystem
damage, or guarantee a mountable volume. It leaves the volume's clean
unmount flag and any orphan cleanup to the filesystem. Keep the original
image and verify recovered content.

## References and tests

The layouts follow Apple's [Technical Note TN1150, Journaling](https://developer.apple.com/library/archive/technotes/tn/tn1150.html)
and the modern transaction flags, sequence fields and checksum spans in
[Apple's journal definitions](https://github.com/apple-oss-distributions/hfs/blob/main/core/hfs_journal.h)
and [journal implementation](https://github.com/apple-oss-distributions/hfs/blob/main/core/hfs_journal.c).
The tests generate their own images and require no mount privileges.

```sh
cargo test --locked --no-default-features --test hfsjournal
cargo test --locked --no-default-features --lib hfs::
```
