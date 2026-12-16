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
| `partition_none,blocksize,1024,options,mode_ext2,search` | Check for ext2/3 pointer blocks on a 1 KiB grid |
| `partition_none,ext2_group,0,ext2_group,2,search` | Groups 0 and 2 on a whole-image ext volume |
| `partition_i386,1,ext2_inode,1993,freespace,search` | Free runs in the group containing inode 1993 on slot 1 |

## Run a script

```sh
rescue --json scan disk.img --photorec-cmd 'partition_none,fileopt,everything,disable,png,enable,search'
rescue recover disk.img -o saved --photorec-cmd 'partition_gpt,3,blocksize,4096,search'
rescue /d saved /cmd disk.img 'partition_none,search'
```

Choose one recovery command and a new destination. The last form is a positional alias for `recover`. It writes directly into the named new directory. Unlike PhotoRec's numbered directories, a previous directory is never reused. The CLI's `--sector-size` sets the table reader's sector size for `--photorec-cmd`. Use `--alignment` for the corresponding start grid outside scripts. All grids are relative to the chosen volume origin even in a free-space scan.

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
  volume. Otherwise it searches byte by byte and uses 512-byte units for
  fragment checks. Specify the block size when the volume is damaged.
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
  Rescue’s format checks. `mode_ext2` enables indirect block detection
  independently of `paranoid_bf`. These approximate the upstream options.
- End with exactly one `search`. Only printable ASCII without spaces is
  allowed, up to 65,536 bytes. Empty tokens, repeated partition numbers,
  repeated space or block size directives, an empty final format set and
  unsupported commands fail validation. Interactive mode, geometry edits,
  session files and disabling validation are unsupported.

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
pixel stream. Supported sequential JPEGs must fail entropy decoding before
a new layout is considered, then decode successfully. Single-member gzip
and classic ZIP follow the [fragment search](fragments.md) payload checks.
ZIP needs intact local sizes, no encryption or descriptor and a STORE or
DEFLATE member. Other formats, estimates and partial copies keep their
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
Rescue combines `DB` and `db`, so both must finish in the same state.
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
[NOTICE](../NOTICE) and `mke2fs` from e2fsprogs on PATH.

```sh
cargo test --lib photorec_cmd
REFERENCE_BIN=/path/to/testdisk/src cargo test --test photorec_cmd -- --include-ignored
```

Three scripts select a PNG, a BMP or both from a temporary raw image. Five
more use synthetic ext2 geometry and distinct BMPs on and off the 1 KiB
grid. They cover group zero, repeated and discontiguous targets, inode
selection and a 512-byte override. Three PNG cases insert single and
double-indirect patterns. A fourth uses `mke2fs` to allocate a PNG large
enough to require both tables. The tests compare recovered bytes from
PhotoRec, the Rust library and the default Rust CLI’s `/d … /cmd` form.
They verify that inputs remain unchanged. The reference comparison uses volumes
at offset zero and avoids inode multiples at group boundaries. It excludes
free-space maps and damaged payloads. Run `cargo test --test fragments indirect`
for additional Rust checks across all five supported families.
