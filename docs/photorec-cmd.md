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
  Use a decimal power of two from 512 through 65536. Without this option
  Rescue can search byte by byte. PhotoRec can infer a block size.
- `fileopt` takes one or more selector and `enable` or `disable` pairs.
  Apply them left to right. Start with `everything,disable` for an allowlist.
  `everything,enable` includes opt-in PhotoRec recovery families.
- `options` accepts `keep_corrupted_file` or `keep_corrupted_file_no` to
  toggle partial results. `paranoid_bf` enables Rescue’s bounded
  [fragment search](fragments.md) and `paranoid` disables it. Both retain
  Rescue’s format checks. These approximate the upstream options.
- End with exactly one `search`. Only printable ASCII without spaces is
  allowed, up to 65,536 bytes. Empty tokens, repeated partition numbers,
  repeated space or block size directives, an empty final format set and
  unsupported commands fail validation. Interactive mode, geometry edits,
  session files, ext group/inode lists and disabling validation are unsupported.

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
file validation, naming and estimates apply.

## Reproduce the comparison

Run from the repository root with a trusted build of the revision in
[NOTICE](../NOTICE).

```sh
cargo test --lib photorec_cmd
REFERENCE_BIN=/path/to/testdisk/src cargo test --test photorec_cmd -- --include-ignored
```

The test creates a temporary raw image with a PNG and a BMP. Three scripts
select PNG alone, disable PNG after enabling both, or select both. It compares
the recovered bytes and checks the input remained intact. This covers aligned
whole-image filtering. Filesystem layout, free space and damaged files are
outside this comparison.
