# Continue an interrupted file recovery

For a C PhotoRec `photorec.ses` file, see [importing remaining search ranges](photorec-session.md). The steps below apply to Rescue recovery directories.

Use `recover --continue-from` after a cancellation or an error that left a complete prefix of saved files. Keep the old directory intact. Choose a **new directory** on storage separate from the source. Allow space for another copy of all previously recovered files and the remaining results.

For example, if the first command stopped after reaching its file limit, increase the limit for the second command.

```sh
rescue recover disk.img --formats jpg,png --max-files 100 -o /mnt/recovery/first
rescue recover disk.img --formats jpg,png --max-files 1000 --continue-from /mnt/recovery/first -o /mnt/recovery/second
rescue verify /mnt/recovery/second
```

The second directory contains the entire recovery on success. It can be on another drive. The first directory stays unchanged, with no hard links connecting the two sets of files. If interrupted again, use the most recent intact directory as the next input and choose another fresh output path.

## Matching the previous run

* Use the same stable, read-only image or complete EWF set and the same release of Rescue. Keep the same selected range, format rules, custom signatures, model, per-file limit, embedded and partial settings, fragment options, free-space selection, and ext group and inode lists in the same order.
* You can change the worker count, chunk size and total file and byte limits. Limits, progress, events and totals include earlier files. Reduce the chunk size if the previous attempt hit the per-chunk signature limit.
* Keep `resume.json`, `manifest.jsonl`, each recovered file and the cancellation summary together. An error may leave no `summary.json`. A successful summary, active run, missing descriptor, unexpected entry, damaged file or unfinished manifest row prevents continuation. If a crash left temporary files or torn records, preserve that directory and start a fresh recovery without `--continue-from`. Older directories without a descriptor remain verifiable.
* Use private, stable directories with trusted parents. The filesystem must support file locking. Do not change files or replace directories while either run is active.

## What the engine checks

The descriptor contains the range and SHA-256 fingerprints of the recovery settings and opened source metadata. It omits paths. The source check covers each segment's size, modification time and platform file identity information. This can detect accidental changes, but cannot guarantee an immutable source or prove the authenticity of unsigned local files.

The engine **replays the scan from the start of the selected range**. A progress count can include an entire chunk before all its candidates have been processed. A previous file can also cover several physical runs with recoverable gaps or have an ending determined by a later header. Replay rebuilds those decisions and the original work budgets. It can take as long as a fresh recovery or longer.

For each earlier finding, Rescue generates the filename from the scan, streams the saved bytes into a private temporary file while comparing them against the open image, computes SHA-256 and requires an exact match with the original manifest row. Only then does it publish the copy without replacing existing files. Manifest paths and offsets never direct reads. A mismatch can leave a verified prefix in the new directory with no successful summary. Subsequent findings use the ordinary recovery path.

Library callers can use `rescue::resume_targeted(image, previous, output, opts, groups, inodes, cancel, event)`. Pass empty slices for both target lists to scan the whole selected range. Physical acquisition uses a separate [acquisition resume procedure](acquire.md).
