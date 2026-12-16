# Export the bytes left after carving

Use the same stable image and a completed carving directory. Choose a fresh file outside that directory on separate storage. For EWF input, use the first segment as usual. The export contains decoded bytes.

```sh
rescue recover disk.img --formats jpg,png -o /mnt/recovery/photos
rescue remaining disk.img --dir /mnt/recovery/photos -o /mnt/recovery/image_remaining.dd
```

The Rust entry point is `rescue::remaining(image, dir, output, cancel)`. It returns a `RemainingReport` with the original `range_offset` and `total`, `skipped_allocated`, the verified file count, `carved_bytes`, the number of remaining `runs`, output `bytes` and the output `sha256`.

## Layout and offset mapping

Like PhotoRec's `gen_image` in `src/phrecn.c`, Rescue concatenates remaining ranges in ascending source order with no padding or headers. PhotoRec uses the search list left in memory after its passes. Rescue reconstructs the search window and subtracts the **exact physical bytes** reported for saved files. The resulting boundaries may differ from PhotoRec's block boundaries. Overlapping files count once. For a fragmented file only its pieces count, leaving the gaps available. Partial and estimated files also count, so their uncertain endings affect the export. If no bytes remain, the explicit export produces an empty file.

For example, a 1,000-byte search beginning at source offset 100 with one recovered file covering offsets 300 through 499 produces the following two runs.

| Export offsets, inclusive | Original image offsets, inclusive | Bytes |
| --- | --- | --- |
| 0–199 | 100–299 | 200 |
| 200–799 | 500–1,099 | 600 |

Within a run, add the displacement from its export start to its original start. The export start equals the sum of all earlier remaining run lengths. Keep the original image, manifest and summary to reconstruct these ranges. The compact file has no embedded map. Bytes on opposite sides of a join become neighbors, so rescanning it can produce false matches. Use the original image for filesystem or partition analysis.

## Checks and limits

* Rescue verifies the saved files and summary and compares every file hash to bytes from the same open source, in logical fragment order. When present, `resume.json` must also match the source metadata and window. Older runs and organized copies may lack that descriptor. Hashes alone cannot identify uncarved bytes, especially if there were no findings. Use only your own stable recovery files and trusted directories.
* For a free-space recovery, Rescue rereads the allocation map, clips free runs to the search window, validates the skipped-byte count and checks that all recovered ranges were free. A run with nonzero `skipped_unselected` cannot be exported because the summary lacks the excluded group boundaries. Incomplete or failed recoveries cannot be exported.
* At most 1,048,576 physical extents can be sorted per export before overlaps are combined. Each contiguous file contributes one extent and each fragment contributes one. The range list uses up to 16 MiB. Copies and source hashes use a 128 KiB buffer. Filesystem readers and EWF decoding use additional memory.
* The original image and recovery directory are opened read-only. Rescue stages the result in the destination parent, checks the source again and publishes without overwriting. Cancellation or validation failure prevents publication. For a successful export, `bytes + carved_bytes + skipped_allocated` equals `total`.
