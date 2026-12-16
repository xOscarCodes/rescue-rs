# TestDisk recovery commands

`rescue::testdisk_cmd::parse` reads the comma-separated argument following
the image in TestDisk's `/cmd` syntax. It returns a plan for a single operation.
The caller supplies image and output paths separately. Parsing performs no I/O.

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
Executors must check support for the requested geometry and keep reads within
the image even when the cylinder count rounds up.

- `analyse` also accepts the spelling `analyze`. Optional `backup` precedes
  optional `search`.
- `advanced` accepts one optional decimal table slot before the action. An
  omitted slot requests the default selection. Resolve explicit slots by
  original table number and reject missing slots. For a whole filesystem
  image use `partition_none` with no slot or slot 255.
- `list` accepts `recursive`, `fullpathname` and `filecopy` in any order.
  `undelete` alone requests inspection. The additional `allundelete` token
  requests recovery, as in TestDisk's NTFS undelete menu. Filesystem
  support depends on the executor.

Tokens are case-sensitive. The parser rejects empty tokens, spaces, non-ASCII
characters, control characters, scripts over 65,536 bytes, extra actions,
paths and commands that modify the source. Unsupported suffixes invalidate
the entire plan.
