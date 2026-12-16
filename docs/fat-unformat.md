# Recover files after a quick FAT format

A quick format can replace the root directory and allocation tables while leaving subdirectories and file contents in the data area. The unformat commands scan a regular image for these surviving directories. They leave the filesystem unchanged.

**Every result is an estimate.** Without the original allocation chain, the reader assumes the file occupied consecutive clusters. A fragmented file, reused space, a discard operation or a second format may give you unrelated bytes. Check the result against known content or an independent hash.

## List and recover

For a 64 MiB standalone image with 512-byte sectors, list candidate files first. Replace the example ID with the absolute directory entry ID from your listing and use a fresh output path on separate storage.

```sh
rescue unformat-list volume.img --offset 0 --length 67108864 --sector-size 512
rescue unformat-recover volume.img --offset 0 --length 67108864 --sector-size 512 --id 1050752 -o recovered.bin
```

The offset and exact volume length are in **bytes**. For a partition in a larger image, specify its byte offset and exclude any trailing partition padding. Logical sectors may be 512, 1024, 2048 or 4096 bytes. The range must be aligned and contain 24 through 4,294,967,295 sectors. Keep the source unchanged between the two commands.

The Rust APIs are `rescue::fatvol::unformat::list(image, base, length, sector, cancel, visit)` and `rescue::fatvol::unformat::recover(image, base, length, sector, id, destination, cancel)`. The listing includes an absolute short-record ID, display path, file size, absolute data offset, inferred cluster size and `estimated = true`. A name such as `/inode_4/Family history.bin` identifies the parent directory by its historical cluster number. Original ancestor names may be lost. Recovery rescans the image, finds the selected ID, writes only the declared length to a private temporary file and publishes without overwriting. It returns the SHA-256 digest of the recovered bytes.

## Batch scan and export

To estimate all eligible files on a standalone, freshly formatted FAT image, run the directory pass with `scan`. This creates no files. Use the same selection and quotas with `recover` and a new directory on separate storage when ready to export.

```sh
script='partition_none,freespace,search,status=unformat'
rescue --json scan volume.img --photorec-cmd "$script" --sector-size 512 \
  --max-files 10000 --max-file-size 1073741824 --max-output-bytes 8589934592
rescue recover volume.img --photorec-cmd "$script" --sector-size 512 \
  --max-files 10000 --max-file-size 1073741824 --max-output-bytes 8589934592 \
  -o /mnt/recovery/fat-estimates
rescue verify /mnt/recovery/fat-estimates
```

Use a [partition selector](photorec-cmd.md) such as `partition_i386,1` in place of `partition_none` for an embedded volume. The selection must cover the exact volume. `freespace` requires a readable current allocation map. `wholespace` allows recovery when the boot record is gone, but still excludes allocated and disputed clusters whenever a FAT survives. If too few free directories survive to infer a layout, the command stops before creating output.

This command runs PhotoRec's directory pass alone. It infers the historical cluster size from surviving directories. Carving filters such as `fileopt` and the `blocksize` grid do not limit which directory records qualify. To look for files by signature, run a separate scan. When importing an [unformat session](photorec-session.md), Rescue also intersects the search with its remaining sector ranges after the saved cursor. It reads volume metadata where necessary, but each directory cluster and each file's complete rounded cluster range must fit inside that intersection. A session that omits the directory evidence needed for inference can fail.

The Rust API is `rescue::fatvol::unformat::run(image, output, &options, sector, &cancel, event)`. Supply `options.offset` and `options.length = Some(volume_bytes)`. An optional `options.scope` must match the image identity and entire selection. Use `output = None` to preview findings or `Some(new_dir)` for export. A single read-only snapshot stays open for discovery and export. Both modes reject the whole plan if it exceeds `max_files`, `max_file_size` or `max_output_bytes`. Files are never shortened to meet a quota.

Findings appear in ascending data offset order. During export, each file receives a name like `f0000000000002800.estimated.bin` derived from its absolute byte offset in hexadecimal. Match the offset against `unformat-list` to find the historical label. No part of that label becomes a host path. The output directory contains the normal SHA-256 `manifest.jsonl` and a `summary.json`. Cancellation during export preserves already published files and marks the run incomplete. Verification checks those copies and the completion status. It cannot confirm that the contiguous estimates reconstruct the original files.

## Evidence and limits

* A current FAT12, FAT16 or FAT32 boot record must match the selected volume. The scanner then considers only runs marked free in the enabled allocation tables, skipping disputed clusters. If no recognizable boot record remains, the scanner searches beyond the first sector without a current allocation check. Recognized competing formats and a plausible BPB with a missing signature are refused. For cases with intact allocation tables, see [FAT boot reconstruction](fat-rebuild.md) and [ordinary FAT recovery](fatvol.md).
* The scanner looks for sector-aligned `.` and `..` entries. At least two directories with distinct cluster numbers must agree on the same data start and cluster size. Multiple matching layouts stop the scan.
* Only the first cluster of each surviving directory is decoded. The reader handles VFAT names, with short-name fallback. It skips deleted records, empty files, out-of-range entries, estimated file runs overlapping each other and runs covering known directory clusters. Files in the lost root or later directory clusters need other recovery methods.
* A scan allows up to 1,048,576 free runs, 65,536 candidate directories, 256 MiB of directory data, 262,144 candidate files and 64 MiB of display names. Very large or heavily fragmented volumes may exceed these limits.

## Validation

The portable fixtures cover all supported sector sizes, embedded partitions, erased tables, overwritten space, overlapping candidates, ambiguous geometry, saved-range gaps, compressed EWF input, source replacement, quota failures, cancellation and output collisions. The optional native test formats temporary FAT12, FAT16 and FAT32 images with `mkfs.fat`, creates two directories with `mmd`, copies a file with `mcopy`, quick-formats again and compares the estimated export byte for byte. It also checks that new allocations suppress recovery.

```sh
cargo test --locked --no-default-features --lib fatvol::unformat
cargo test --locked --no-default-features --test fat_unformat
cargo test --locked --no-default-features --test fat_unformat native_quick_format -- --ignored
```

### Compare with PhotoRec

With the same filesystem tools and a trusted noninteractive build of [the pinned revision](../NOTICE), run

```sh
REFERENCE_BIN=/absolute/path/to/testdisk/src \
  cargo test --locked --test fat_unformat pinned_photorec_unformat -- --ignored --nocapture
```

The test makes temporary regular files and runs PhotoRec twice on each image, both before and after quick formatting. The command uses `partition_none,blocksize,512,fileopt,everything,disable,bmp,enable,SCOPE,search,status=unformat`, replacing `SCOPE` with `freespace` or `wholespace`. The fixed block size and BMP filter constrain subsequent carving. PhotoRec infers the FAT cluster size independently during pass zero. A separate FAT12 probe without the fixed block size timed out after 15 seconds following that pass.

After quick formatting, both PhotoRec scopes and both Rust batch exports recovered the same files byte for byte. The test verifies each Rust manifest, joins the estimates to the listing by absolute data offset and checks the display paths, lengths and contents against the original inputs. It checks the Rust cluster size and PhotoRec's logged selection against the original boot record.

| Image | Cluster bytes | 6-byte file | 42,000-byte file |
| --- | ---: | --- | --- |
| FAT12, 1,440 KiB | 512 | `/inode_2/SHORT.TXT` | `/inode_3/Family history.bin` |
| FAT16, 32 MiB | 2,048 | `/inode_2/SHORT.TXT` | `/inode_3/Family history.bin` |
| FAT32, 64 MiB | 512 | `/inode_3/SHORT.TXT` | `/inode_4/Family history.bin` |

Before formatting, PhotoRec's whole-space pass copied both live files in each image. Its free-space pass reported that it could not find the cluster size and copied nothing. Rust refused to infer a layout because the directories were still allocated. Rust has no whole-space override for a recognized FAT volume.

The pinned build logged `Pass 1 +4294967294 files` and a subsequent total of zero after copying two files. The test verifies the unformat pass, its `fat_copy_file` records and the files on disk, excluding the XML report. These results cover contiguous files in two surviving directories. They do not establish parity for fragmented or partially overwritten data.
