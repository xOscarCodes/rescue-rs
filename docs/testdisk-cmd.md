# TestDisk recovery commands

Use `testdisk` to inspect a stable image. For an export, supply `testdisk-copy` and a new destination on a separate drive. These examples show alternatives. Choose a slot that exists in the image.

```sh
rescue --json testdisk disk.img 'partition_gpt,analyse,search'
rescue /cmd disk.img 'partition_gpt,advanced,3,list,recursive,fullpathname'
rescue testdisk-copy disk.img 'partition_gpt,analyse,backup' -o /mnt/recovery/layout.log
rescue /d /mnt/recovery/tree /cmd disk.img 'partition_gpt,advanced,3,list,filecopy'
rescue testdisk-copy disk.img 'partition_gpt,advanced,3,undelete,allundelete' -o /mnt/recovery/deleted --max-files 1000 --max-output-bytes 2147483648
rescue verify /mnt/recovery/deleted
```

The `/cmd` alias selects the read-only command. `/d PATH /cmd` selects an export or a [PhotoRec recovery](photorec-cmd.md) according to the script. Use a **new file** for a [partition backup](backup.md) and a **new directory** for a filesystem export. `backup,search` records the on-disk table before any inferred partitions. The program never writes a table or boot sector into the source.

The [MCP tools](mcp.md) are `rescue_testdisk` and `rescue_testdisk_copy`. Library callers use `rescue::testdisk_cmd::parse(script)?` and check `needs_output()` before calling `execute`. Parsing performs no I/O. Execution holds one open image and confines filesystem reads to the selected volume. A visitor receives listed entries or copied records and the caller supplies a cancellation token.

## Supported scripts

| Script | Requested operation |
| --- | --- |
| `analyse` | Inspect the detected partition table |
| `partition_gpt,analyse,search` | Include the deeper search |
| `partition_i386,analyse,backup,search` | Save the MBR partition layout and include the deeper search |
| `geometry,N,4096,analyse` | Use 4096-byte logical sectors |
| `partition_none,advanced,list` | List the root of a filesystem image |
| `partition_i386,advanced,5,list,recursive,fullpathname,filecopy` | List paths recursively and request a copy from logical partition 5 |
| `partition_gpt,advanced,3,undelete,allundelete` | Request recovery of deleted files from GPT slot 3 |

The optional first token selects a table. Supported spellings are
`partition_i386` (MBR), `partition_gpt`, `partition_mac` (APM), `partition_sun`,
`partition_xbox`, `partition_humax` and `partition_none` (whole image).

An optional `geometry` precedes the operation. Specify each field at most once
as a key followed by a positive decimal value, as in `geometry,H,16,S,63`.
The parser records cylinders (`C`), heads per cylinder (`H`, up to 255),
sectors per track (`S`) and bytes per sector (`N`, 512, 1024, 2048 or 4096).
A cylinder count must agree with the image size rounded up to the next full cylinder. The [geometry display](architecture.md) never changes the capacity of the image.

- `analyse` also accepts the spelling `analyze`. Optional `backup` precedes
  optional `search`.
- `advanced` accepts one optional decimal table slot before the action. An
  omitted slot selects the first data volume. With automatic detection and
  no data partitions it tries the whole image. Missing or ambiguous explicit
  slots fail. For a whole filesystem
  image use `partition_none` with no slot or slot 255.
- `list` accepts `recursive`, `fullpathname` and `filecopy` in any order.
  `undelete` alone requests inspection. The additional `allundelete` token
  recovers deleted records across the supported [filesystems](guide.md#browse-and-export-a-filesystem-record).
  `filecopy` always recurses. `recursive` affects the listing and
  `fullpathname` affects its text display. JSON always includes the path.
  Tree exports follow [strict copy rules](fs-copy.md) and create a manifest.
  For a partially reused NTFS stream use [individual recovery](ntfs.md).

Tokens are case-sensitive. The parser rejects empty tokens, spaces, non-ASCII
characters, control characters, scripts over 65,536 bytes, extra actions,
paths and commands that modify the source. Unsupported suffixes invalidate
the entire plan.
