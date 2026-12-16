# Copy a directory tree from a disk image

Use a stable raw image or numbered EWF set. Choose a **new folder** on separate storage under a private parent directory. The example uses a volume beginning at byte 1048576.

```sh
rescue fs-list image.dd --offset 1048576
rescue fs-copy image.dd --offset 1048576 --path /Photos -o saved-photos
rescue fs-copy image.dd --offset 1048576 --path /Photos --deleted --max-files 500 --max-output-bytes 1073741824 -o deleted-photos
```

Use the displayed spelling from `fs-list`. The default path `/` covers the entire volume. A path selects an exact file or all descendants of a directory. Matching is case sensitive and respects component boundaries, so `/Photos` excludes `/Photos2`. A final slash is optional. Relative paths, backslashes, repeated separators, dot and dot-dot components are rejected. An unknown path fails before creating the output directory.

The readers cover FAT12/16/32, exFAT, NTFS, ext2/3/4, HFS+/HFSX and ReiserFS 3.x. By default both live and recoverable deleted entries are eligible. `--deleted` selects only entries the reader marks deleted. HFS+/HFSX and ReiserFS currently list live entries only. Stale metadata cannot establish whether previously deleted contents survived.

## Ordering and quotas

The reader completes the listing before starting a copy. A private temporary file beside the destination stores selected records. Listing, allocation checks and file recovery use the same open source snapshot. Replacing the source pathname cannot redirect subsequent reads. Keep the source and destination parent stable throughout the run.

* The file limit counts each saved path, including empty files, hard-link aliases and separately listed streams or forks.
* The byte limit counts logical file contents, including sparse holes. Leave room for the temporary record list, the manifest and filesystem overhead.
* Files are considered in listing order. A file that does not fit is skipped whole. A later, smaller file can still fit. A limit of zero is literal.
* The reader rechecks each selected record by ID before recovery. On large trees repeated metadata lookups can take time. Empty directories and host file attributes are not recreated.

## Read the result

| Output | Contents |
| --- | --- |
| `files/` | Copies under their encoded volume-relative paths, including the selected directory itself. |
| `manifest.jsonl` | One JSON object per completed file. `entry` contains the original display path, record ID, filesystem, size and flags. `output` is the relative path to the saved file. `sha256` covers its logical contents. |
| `summary.json` | Published on success. `files` and `bytes` are completed totals. `skipped` counts matching files the reader cannot recover or the quotas exclude. `limited` indicates at least one recoverable file exceeded a quota. |

The output folder must not exist. Each file is published without replacing an existing name. On Unix the program requests mode 0700 for new directories. On Windows they inherit parent permissions. Do not let another process change the destination tree during recovery.

The output names use ASCII letters, digits, underscores, hyphens and interior periods. Other bytes, leading or trailing dots, stream separators and Windows device names use percent escapes. Long components use a hash suffix. Paths deeper than 12 directories or longer than 160 encoded bytes before collision handling use a hashed parent directory. Files and directories that collide under ASCII case folding receive numbered suffixes. Treat the manifest's `entry.path` as a label. Use `output` to locate the actual file, without decoding escapes.

After cancellation or a recovery error, already saved files can remain. An absent summary indicates an incomplete run. Start a retry in a fresh folder. The manifests here describe filesystem records and use a different schema from the carving manifests checked by `rescue verify`.

## Library

`rescue::filesystem::copy(image, base, destination, &options, cancel, visit)` returns a `CopySummary` and sends one `CopyRecord` per completed file to the visitor. `CopyOptions::default()` selects `/`, includes live and deleted records, and permits 100000 files and up to `u64::MAX` logical bytes. Override `path`, `deleted_only`, `max_files` or `max_bytes` as needed.

Run portable tests with `cargo test --no-default-features --lib --test fs_copy`. The fixtures exercise nested and deleted entries, EWF input, quotas, cancellation, source replacement, hostile names and no-clobber publication.
