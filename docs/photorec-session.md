# Recover the remaining ranges in a PhotoRec session

Use a saved `photorec.ses` with a stable image of the **same disk**. Keep
earlier PhotoRec output separately. Rescue only recovers files from the
remaining search space. The session contains no source fingerprint and
does not record the logical sector size. Verify the image and sector size
before starting. Choosing a different image or sector size can silently
select the wrong data even when all addresses fit.

```sh
rescue --json scan disk.img --photorec-session saved/photorec.ses --sector-size 512
rescue recover disk.img --photorec-session saved/photorec.ses --sector-size 512 \
  --max-files 10000 --max-output-bytes 8589934592 -o /mnt/recovery/new
rescue verify /mnt/recovery/new
```

Supply the image, session file and new destination explicitly. The session's
device name is ignored, even when it contains spaces or non-UTF-8 bytes.
Rescue never discovers a session automatically, uses a path from it, changes
it or opens the source for writing. Use stable regular files with trusted
parents and place output on separate storage. A dry scan creates no output.

In Rust, use `rescue::photorec_session::run(image, session, 512, output,
&policy, &cancel, event)`. Start with `rescue::Options::default()` and set
resource limits, scan buffers, embedded hits, compatibility mode or the
optional model and signature paths as needed. Pass `None` to scan or
`Some(new_dir)` to recover. Use `--signature-file` for a saved
`custom,enable` selection. Only the caller can supply that file.

## Which bytes are scanned

- The sector size defaults to 512 bytes in the CLI. It can be 512, 1024,
  2048 or 4096. Rescue resolves the saved partition table and slot on the
  opened image. A missing slot is an error. Slot 255 denotes the whole image.
- Each `first-last` record uses **absolute, inclusive** sector numbers.
  Rescue checks all rows, including those before the cursor. It rejects
  unordered, overlapping, reversed, overflowing and out-of-partition
  records. A partial last sector ends at the real partition boundary.
- When present, the saved cursor is the first absolute sector to search.
  It must belong to a saved range. For example, with `2-8` and `12-15`
  and cursor 5, Rescue searches sectors 5 through 8 and 12 through 15.
  It never retries the entire image when no usable ranges remain.
- `freespace` intersects those ranges with the current filesystem allocation
  map. A supported, readable map is required. `wholespace` uses the saved
  ranges directly. Ext group and inode selections are already reflected
  in the saved ranges.
- During signature carving, a saved `blocksize` sets the search grid and fragment unit independently
  of the logical sector size. Supported values are powers of two from 512
  through 65,536 bytes. Each remaining run starts its own grid. Adjacent
  rows on that grid can form a single run. Candidate reads, file copies and
  fragment searches stay inside the individual run.
- Progress covers the selected partition. `skipped_unselected` includes
  the prefix before the cursor and omitted sectors. `skipped_allocated`
  counts allocated bytes inside the remaining selection. Quotas, probe
  limits and fragment work limits are shared across all runs.

## Supported saves and limits

The importer reads the format written by
[sessionp.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/sessionp.c).
It requires a decimal timestamp prefixed with `#`, a device and saved
command line, then at least one range. The final line must be terminated.
LF and CRLF are accepted. The 40,960 trailing zero bytes may be present
or omitted entirely. Sessions are limited to 16 MiB, 262,144 range records
and 65,536 command bytes. Empty reservations, incomplete padding, extra
commands and unsupported options fail validation.

The [PhotoRec command parser](photorec-cmd.md) supplies the table,
registration and option mappings. An empty `fileopt` list in a session
means default registrations. `inter` ends the saved script without opening
an interactive prompt. Rescue runs one bounded scan in source order.

| Saved pass | Recovery behavior |
| --- | --- |
| `unformat` | Search for surviving FAT directories and export eligible contiguous estimates. Apply all saved ranges, including the cursor, to directory clusters and complete file allocations. |
| `find_offset` | Use the recorded block size, or the logical sector size when absent. Skip PhotoRec's interactive and statistical block size discovery. |
| `ext2_on`, `ext2_off` | Enable or disable indirect block detection for the saved pass. |
| `ext2_on_bf`, `ext2_off_bf` | Apply the corresponding indirect block setting and [bounded fragment search](fragments.md) at saved run starts. For these passes adjacent rows stay separate. |
| `ext2_on_save_everything`, `ext2_off_save_everything` | Use [block estimates](photorec-cmd.md#block-estimates) for covered families, enable partial results and disable general fragment search. |

For a [FAT unformat pass](fat-unformat.md), Rescue can read volume metadata such as the boot sector and FAT outside the remaining ranges. It limits directory discovery and file recovery to the selected sectors. A clipped directory may leave too little evidence to infer geometry. Historical names are display hints. File type selection and block size affect subsequent carving in PhotoRec, which Rescue leaves as a separate operation.

File validation, partial recovery
and fragment reconstruction follow Rescue's rules. The importer cannot
restore an unfinished file's in-memory state or reproduce PhotoRec's
reverse search and repeated passes. A checkpoint can lag the previous
output, so duplicates are possible.

Use the session alone, without a manual search selection, `--photorec-cmd`
or [native continuation](resume.md). If interrupted, run the same session
again with another fresh destination. The descriptor fingerprints the
effective ranges so an ordinary continuation cannot broaden the scan.
[Remaining export](remaining.md) rejects summaries with unselected bytes
because they do not record the full range list.

## Reference check

`tests/photorec_session.rs` reconstructs two saves from the pinned C build,
including the original SHA-256 values, on a synthetic 64 MiB image. The
regular tests need no C executable. To compare both recoveries with
PhotoRec's own `resume` command, point `REFERENCE_BIN` to a trusted
noninteractive build directory and run

```sh
cargo test --test photorec_session compare_with_photorec_resume -- --ignored
```

The comparison gives the C executable its own disposable copies of the
image and sessions. It checks recovered positions, file counts and bytes.
