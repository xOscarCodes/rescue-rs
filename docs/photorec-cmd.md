# PhotoRec recovery commands

Pass one comma-separated script after the image argument of PhotoRec’s
`/cmd` syntax. Keep the image, destination and any custom signature file
separate from the script. Quote scripts that contain shell wildcard characters.

| Script | Selection |
| --- | --- |
| `partition_none,search` | Whole image, default PhotoRec recovery families |
| `partition_none,fileopt,everything,disable,jpg,enable,png,enable,wholespace,search` | Only JPEG and PNG families |
| `partition_gpt,3,fileopt,everything,disable,mov,enable,freespace,search` | MOV family in unallocated space of GPT slot 3 |
| `partition_i386,1,blocksize,4096,options,keep_corrupted_file,search` | First MBR slot, 4 KiB alignment, allow partial results |
| `partition_none,fileopt,everything,disable,png,enable,blocksize,512,options,paranoid_no,search` | Estimate PNG-family files in 512-byte blocks |
| `partition_none,options,expert,lowmem,search` | Search on a sector grid with one worker and smaller chunks |
| `partition_i386,1,geometry,N,4096,blocksize,512,search,16` | Start at absolute byte 65536 in MBR slot 1, then check every 512 bytes |
| `partition_none,blocksize,1024,search,status=ext2_on` | Start a recovery pass with ext pointer detection on a 1 KiB grid |
| `partition_none,blocksize,1024,options,mode_ext2,search` | Check for ext2/3 pointer blocks on a 1 KiB grid |
| `partition_none,ext2_group,0,ext2_group,2,search` | Groups 0 and 2 on a whole-image ext volume |
| `partition_i386,1,ext2_inode,1993,freespace,search` | Free runs in the group containing inode 1993 on slot 1 |

## Run a script

```sh
rescue --json scan disk.img --photorec-cmd 'partition_none,fileopt,everything,disable,png,enable,search'
rescue recover disk.img -o saved --photorec-cmd 'partition_gpt,3,blocksize,4096,search'
rescue /d saved /cmd disk.img 'partition_none,search'
```

Choose one recovery command and a new destination. The last form is a positional alias for `recover`. Both `/d` and `-d` work with `/cmd`. Rescue writes directly into the named new directory and never reuses a previous directory. The CLI's `--sector-size` sets the table reader's sector size for `--photorec-cmd`. Use `--alignment` for the corresponding start grid outside scripts.

MCP clients can supply `photorec_cmd` on `rescue_scan` or `rescue_recover`. The former always runs a dry scan. The latter requires the normal output grant. Use `rescue::photorec_cmd::parse(script)?.resolve(image, 512, cancel)?` for resolved Rust options.

## Selection rules

The optional first token can be `partition_none`, `partition_i386` (MBR),
`partition_gpt`, `partition_mac` (Apple partition map), `partition_sun`,
`partition_xbox` or `partition_humax`. Omit it to detect the table.
A decimal partition number selects the original table slot. Sun slices start
at 0, MBR logical partitions begin at 5 and 255 denotes the whole image.
An omitted number requests the default partition. Use `partition_none` to
explicitly scan a whole image. A missing explicit slot is an error.

- `wholespace` (default) searches the selected range. `freespace` requires a
  supported allocation map. Rescue also accepts `whole` and `free`.
- `blocksize,N` requests alignment and sets the fragment block size.
  Use a decimal power of two from 512 through 65536. For ext group or inode
  selections the default is the filesystem block size. With `mode_ext2`
  alone, Rescue also uses the primary superblock on a recognized ext
  volume. Otherwise a script with `geometry`, `options,expert`,
  `options,paranoid_no` or a direct recovery pass uses the search sector size.
  Ordinary scans search byte by byte and use 512-byte units for fragment
  checks. Specify the block size when the volume is damaged.
- `ext2_group,N` and `ext2_inode,N` select [whole block groups](ext-search.md)
  on ext2, ext3 and ext4. Repeat the directive before each decimal number.
  Use either group numbers or inode numbers in one script. Repeated numbers
  count once. `freespace` intersects the selection with free runs.
- `fileopt` takes one or more selector and `enable` or `disable` pairs.
  Apply them left to right. Start with `everything,disable` for an allowlist.
  `everything,enable` includes opt-in PhotoRec recovery families.
- `options` accepts `keep_corrupted_file` or `keep_corrupted_file_no` to
  toggle partial results. `paranoid_bf` enables Rescue’s bounded
  [fragment search](fragments.md) and `paranoid` disables it. Both retain
  Rescue’s format checks. `paranoid_no` requests [block estimates](#block-estimates).
  The last of these three settings wins. `mode_ext2` enables indirect block
  detection independently of `paranoid_bf`.
- `options,lowmem` limits the scanner to one worker and chunks of at most
  256 KiB, plus the overlap needed for signatures. A smaller requested
  `--chunk-size` still applies. Rust callers can use
  `command.with_scan_buffers(threads, chunk_size)?` before `resolve`.
  This reduces scan buffers only. Format checks, hit lists, fragment
  searches and image caches use additional memory. Output quotas,
  validation and the selected range still apply. The C low-memory option
  discards old search records as it works.
- `options,expert` uses the fixed search grid described above. It does not
  prompt for FAT unformatting, a block size or a destination for remaining
  bytes. Use [remaining](remaining.md) separately for the latter.
- Include exactly one `search`. Only printable ASCII without spaces is
  allowed, up to 65,536 bytes. Empty tokens, repeated partition numbers,
  repeated space, geometry or block size directives, an empty final format
  set and unsupported commands fail validation. Scripts cannot enter
  interactive mode or open a session file.

## Block estimates

Use `options,paranoid_no` when you need to inspect possible files even if
the final format check fails. With a 512-byte block size, a 69-byte PNG can
yield a 512-byte copy. **The trailing bytes may belong to other files.**
Treat every `.estimated.` copy as untrusted. Its SHA-256 identifies the
bytes copied and cannot establish the original file boundary.

PhotoRec [skips its final file check](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/photorec.c#L655)
and still applies header rules, minimum sizes and
[streaming checks](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/psearchn.c#L204).
Rescue approximates this behavior for 134 families. The table covers the original 14. See [24 additional readers](photorec-blocks.md) for MOV, TIFF, TAR and FLAC among others, and [96 more selectors](photorec-more-blocks.md) for record, stream and length checks.

| Family | How the estimate ends |
| --- | --- |
| BMP, 7z, FDS, NES | Block containing the declared end |
| SQLite | Block covering the page count if the change counters agree, otherwise the next header |
| RIFF | Size field or AVI continuation check. RIFX runs to the next header |
| PNG, JNG, MNG | Block containing the end chunk type. Invalid chunk names discard the candidate |
| JPEG, GIF, Ogg | Marker, sub-block or page checks with format-specific lookahead |
| PDF | Length in a linearization dictionary, otherwise the next header |
| ZIP, FBX, CHE | Next header |

An accepted header ends a pending estimate even when its streaming check
later fails. Estimates cannot exceed the selected range, free run, per-file
limit or 16 MiB. Rescue never pads the
copy. File count and total output quotas still apply. Ordinary ZIP member
headers can split a package. JPEG metadata, AVI streams, nested headers
and package suffixes can differ from PhotoRec. Other families retain
their ordinary readers. An active fragment or indirect-block search keeps
its normal validation for eligible signatures.

Rust callers may set `Options::paranoid_no` directly. Set `alignment` to
match the desired block grid. Without alignment, direct library calls
search byte by byte and estimate in 512-byte units. This setting is
independent of `photorec_compat` and `keep_corrupted_file`. It does not
affect identification or `fidentify`. A resumed recovery must use the
original setting.

Use [`--photorec-session FILE`](photorec-session.md) to import remaining search ranges from a supported saved session. Supply the image separately. A script and a session are mutually exclusive.

Recovery checks the selected volume bounds and image identity again before scanning. Free-space scans read allocation metadata only from within the selected partition, even if the boot record describes a larger filesystem. A shortened native `--length` alone controls how much data to search.

## Recover from a quick FAT format

Start with a dry scan on a copy of the volume. Keep the output on separate storage.

```sh
rescue scan volume.img --photorec-cmd 'partition_none,wholespace,search,status=unformat'
rescue recover volume.img -o recovered --photorec-cmd 'partition_none,wholespace,search,status=unformat'
rescue verify recovered
```

This pass infers historical cluster geometry from surviving directories. Every saved file is an estimate. The engine uses directory sizes, skips current allocations where a FAT survives and never trusts a historical filename as a host path. See [FAT unformat](fat-unformat.md) for original names, free-space checks and comparison cases. The signature selection (`fileopt`) and `blocksize` do not filter directory entries. A direct script needs the entire selected volume. For [saved sessions](photorec-session.md), both directories and complete file allocations must lie within the remaining ranges.

PhotoRec may continue into signature carving after unformatting. Rescue stops after the directory pass. Run a separate scan without `status=unformat` if needed. Do not combine the unformat pass with ext targets or `--continue-from`.

## Geometry and starting sector

Use `geometry` once with one or more field and decimal value pairs. For
example, `geometry,H,16,S,63,C,100,N,512` caps the image at 100 cylinders
of 16 heads × 63 sectors × 512 bytes. `H` accepts 1 through 255 and `S`
accepts a positive sector count per track. Unspecified values default to
255 and 63. A positive `C` sets the cylinder count. By default Rescue
rounds the number of complete sectors up to whole cylinders. The scan
stays inside both the original partition and the real image. An empty
intersection or overflowing byte address is an error.

PhotoRec's [command handler](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/phcli.c)
applies geometry **after** reading the partition table. The table reader
uses `--sector-size` or 512. Then `N` can change the search sector size to
512, 1024, 2048 or 4096 bytes. It leaves partition byte coordinates intact.
When `blocksize` is smaller than `N`, multiple starts with the same extension
in one sector can collide under PhotoRec’s sector-based filename scheme.
Rescue keeps each recovered file separately.

End the script with one of the following forms.

| Ending | Behavior |
| --- | --- |
| `search` | Use the selected options from the partition start |
| `search,SECTOR` | Use the supplied `blocksize` and begin at an absolute sector |
| `search,status=unformat` | Run only the [FAT directory recovery pass](fat-unformat.md) on the whole selected volume |
| `search,status=find_offset` | Use an explicit block size or discover a search grid |
| `search,status=ext2_on_bf` or `search,status=ext2_off_bf` | Start fragment checks at run boundaries. After a contiguous recovery, try the next block. |
| `search,status=ext2_on_save_everything` or `search,status=ext2_off_save_everything` | Skip the final check for [block estimate families](#block-estimates), even with `paranoid`, and enable partial results |
| `search,status=ext2_on` or `search,status=ext2_off` | Start a recovery pass with indirect block checks on or off, overriding `mode_ext2` |
| `search,status=ext2_on,SECTOR` or `search,status=ext2_off,SECTOR` | Begin the direct pass at an absolute sector |

`SECTOR` counts from byte zero of the image in search sector units. It
must land inside the selected range. A starting sector requires a
contiguous whole-space search. Omit it with `freespace`, `ext2_group` or
`ext2_inode`. The grid starts at this byte position when supplied. Otherwise
the grid starts at the volume origin, including during free-space scans.
An explicit starting sector excludes earlier bytes from the whole job.

The direct `_bf` pass accepts no trailing sector. The reference build can ignore it and read earlier sectors. On a fresh contiguous image the first run begins at the selected partition start. The direct pass stops looking for new headers in a run after an invalid start or a reconstructed file. For a full signature search followed by fragment checks, use `options,paranoid_bf,search`. The Rust search does not retrace the C reverse passes.

On a contiguous whole-space search without a starting sector or a specified block size, `status=find_offset` samples up to ten sector-aligned candidate starts. Rescue halves the grid from 64 KiB down to the logical sector size as needed to include those starts. The grid can begin partway into a partition. A later header off that grid can be missed. The sampling pass uses signature prefilters and available short header checks. PhotoRec can reject different headers. If none match, Rescue uses the logical sector size. Free-space scans, ext selections and saved sessions keep their own grids. Sampling reads up to the whole selection before normal scanning starts. It supports cancellation and produces no recovery output.

Other direct passes use the search sector size unless a block size or ext target
sets the grid. A fixed sector grid may differ from PhotoRec's automatic
estimate from the first few headers. These are fresh searches. They do
not load `photorec.ses`, reconstruct prior runs or switch to interactive
mode. Use `--continue-from` for a previous Rescue recovery.

## Ext selection boundaries

Group numbers start at zero and inode numbers start at one. The selection
covers the logical group of each inode. File data can live in other groups.
The primary superblock must pass validation and the full filesystem must
fit in the selected partition. Rescue rejects missing, out-of-range or
mixed selectors. The native `--ext-group` and `--ext-inode` flags can be
combined with each other outside scripts.

The pinned PhotoRec [group calculations](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/ext2grp.c)
omit the partition start and divide the inode number directly by the number
of inodes per group. Rescue adds the partition start and subtracts one before
division. With 16 inodes per group, inode 16 selects group 0 in Rescue and
group 1 in the reference build. Rescue also clips the final group to the
declared volume size.

## Indirect blocks

Use `options,mode_ext2` when scanning an ext2 or ext3 image. PhotoRec
scripts with `ext2_group` or `ext2_inode` enable it automatically. Native
Rust callers can set `Options::mode_ext2` and `Options::fragment_block_size`.
The native group and inode flags alone keep their ordinary behavior.

After twelve data blocks, Rescue checks for the
[PhotoRec pointer pattern](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/psearch.h#L72)
at block boundaries relative to the file signature. A nonzero little-endian
32-bit word starts a sequence increasing by one, or by the number of words
in a block plus one for double indirection. A zero suffix is allowed.
Rescue rejects wrapping sequences and never follows these pointers.

A block can also match this pattern by chance. Rescue preserves intact
files and tests omissions only where it can validate the reconstruction.
PNG and Ogg require valid records and checksums. PNG also requires a valid
pixel stream. Supported sequential and [progressive JPEGs](progressive-jpeg.md) must fail entropy decoding before
a new layout is considered, then decode successfully. Single-member gzip
and classic ZIP follow the [fragment search](fragments.md) payload checks.
ZIP supports [multiple STORE or DEFLATE members](zip-members.md)
and signed descriptors when sizes and checksums can be recovered. Other formats, estimates and partial copies keep their
ordinary contiguous behavior. The reference C heuristic can skip blocks
without these checks.

The search stays within one selected extent or free run. It tries the
fewest skipped blocks first, up to 64 blocks and 256 pending layouts per
depth, under the shared fragment work limits. It declines competing
mappings at the first successful depth even when their bytes match.
A validated mapping takes precedence over `paranoid_bf`. A search that
finds no mapping can fall back to that option's general fragment search.
Recovered files include absolute `fragments` in the manifest. Adjacent
pointer blocks form one gap. The summary includes the fragment counters
and block size. Validation cannot establish original ownership.

## Format compatibility

The parser reads case-sensitive `hint` names and default settings from the
[registration inventory](../src/signatures.json). It selects 330 of 342
built-in recovery keys by default, including [extended formats](formats.md)
that can produce estimates. For example, `mov` maps to `mp4`, `mov/mdat`
to `mdat`, and `tx?` to `fasttxt`. A family may cover several output suffixes.
Scripts and saved sessions select `DB` and `db` independently. For example,
`fileopt,everything,disable,DB,enable` selects the byte-zero signature and
writes `.DB` estimates. Use `db,enable` for little-endian Berkeley DB at byte
12. The corresponding single-registration filters in `Options::formats`
and `--extended --formats` are `+DB` and `+db`. When both are enabled,
Rescue keeps the combined native `db` filter and its lowercase suffix by
default. Add `--photorec-compat` to preserve both original spellings.
Non-recovery hints are unsupported. A separate signature file enables
`custom` by default. The script never supplies a path or loads user settings.

The library functions `photorec_cmd::parse` and `parse_with_signatures`
perform no image or output I/O. Callers resolve the partition and constrain the scan range before recovery. The parser sets `Options::alignment` and `Options::fragment_block_size` when the script includes `blocksize`. Rescue’s limits,
file validation, naming and estimates apply. For ext scripts, `resolve` also
checks the selected groups and sets both block sizes when omitted. Pass the
returned options directly to `run`. For `run_targeted` or `resume_targeted`,
leave the two separate target lists empty. Resume checks the selected numbers
and their type along with the other recovery settings.

## Reproduce the comparison

Run from the repository root with a trusted build of the revision in
[NOTICE](../NOTICE) configured without ncurses and `mke2fs` from
e2fsprogs on PATH. A curses build may prompt during the expert test.

```sh
cargo test --lib photorec_cmd
REFERENCE_BIN=/path/to/testdisk/src cargo test --test photorec_cmd --test photorec_blocks --test photorec_more_blocks --test photorec_db -- --include-ignored
```

Three scripts select a PNG, a BMP or both from a temporary raw image. Five
more use synthetic ext2 geometry and distinct BMPs on and off the 1 KiB
grid. They cover group zero, repeated and discontiguous targets, inode
selection and a 512-byte override. Five PNG cases exercise single and
double-indirect patterns and direct pass selection. A sixth uses `mke2fs`
to allocate a PNG large enough to require both tables. Eleven more scripts
exercise low-memory and expert settings, geometry, original MBR slot
boundaries and absolute search sectors. Three `paranoid_no` scripts compare
28 candidate starts across 14 families on 512-, 1024- and 4096-byte grids.
They include a damaged PNG checksum, invalid headers, streaming errors
and missing ends. One more script restores `paranoid` before searching.

The tests compare recovered bytes from PhotoRec, the Rust library and the
default Rust CLI’s `/d … /cmd` form and verify that inputs remain unchanged.
Eight further scripts cover discovery, both direct fragment passes, adjacent file starts and final block estimates. Seven automatic discovery cases compare the inferred grid, offset and recovered files. Of 44 script cases, 43 match byte for byte. In the filename collision case,
PhotoRec leaves six BMP files and both Rust interfaces preserve all eight.

Separate comparisons cover five `DB` and `db` scripts and two saved sessions, plus the [56-case block estimate fixture](photorec-blocks.md) on three grids. The [FAT unformat comparison](fat-unformat.md#compare-with-photorec) checks actual exported bytes and the inferred cluster size across three filesystems.

The ext comparisons use volumes at offset zero and avoid inode multiples
at group boundaries. They exclude free-space maps and damaged payloads.
Run `cargo test --test fragments indirect` for additional Rust checks across
all five supported families.
