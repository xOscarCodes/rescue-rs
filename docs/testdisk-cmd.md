# TestDisk recovery commands

Use `testdisk` to inspect a stable image. For an export, supply `testdisk-copy` and a new destination on a separate drive. These examples show alternatives. Choose a slot that exists in the image.

```sh
rescue --json testdisk disk.img 'partition_gpt,analyse,search'
rescue --json /cmd disk.img 'partition_i386,advanced,2,superblock'
rescue /cmd disk.img 'partition_gpt,advanced,3,boot'
rescue /d /mnt/recovery/partition.dd /cmd disk.img 'partition_gpt,advanced,3,copy'
rescue /cmd disk.img 'partition_gpt,advanced,3,list,recursive,fullpathname'
rescue testdisk-copy disk.img 'partition_gpt,analyse,backup' -o /mnt/recovery/layout.log
rescue /d /mnt/recovery/tree /cmd disk.img 'partition_gpt,advanced,3,list,filecopy'
rescue testdisk-copy disk.img 'partition_gpt,advanced,3,undelete,allundelete' -o /mnt/recovery/deleted --max-files 1000 --max-output-bytes 2147483648
rescue verify /mnt/recovery/deleted
```

The `/cmd` alias selects the read-only command. `/d PATH /cmd` selects an export or a [PhotoRec recovery](photorec-cmd.md) according to the script. Use a **new file** for a partition image or [partition backup](backup.md) and a **new directory** for a filesystem export. `backup,search` records the on-disk table before any inferred partitions. The program never writes a table or boot sector into the source.

The [MCP tools](mcp.md) are `rescue_testdisk` and `rescue_testdisk_copy`. Library callers use `rescue::testdisk_cmd::parse(script)?` and check `needs_output()` before calling `execute`. Parsing performs no I/O. Execution holds one open image and confines filesystem reads to the selected volume. A visitor receives listing and copy records, superblock hits, optional header dumps or image progress. The caller supplies a cancellation token.

## Supported scripts

| Script | Requested operation |
| --- | --- |
| `analyse` | Inspect the detected partition table |
| `partition_gpt,analyse,search` | Include the deeper search |
| `partition_i386,analyse,backup,search` | Save the MBR partition layout and include the deeper search |
| `geometry,N,4096,analyse` | Use 4096-byte logical sectors |
| `partition_i386,advanced,2,copy` | Export the raw bytes of MBR slot 2 to one file |
| `partition_gpt,advanced,3,superblock` | Locate ext superblocks or compare HFS volume headers |
| `partition_none,advanced,boot,dump` | Inspect FAT, exFAT or NTFS boot records and print their bytes |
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

## Copy a partition

The `copy` action reads the entire selected range, including unallocated space and any deleted data. It works with unrecognized filesystems. Choose `partition_none,advanced,copy` for the whole image. Use `list,filecopy` to export a file tree.

Both `copy` and `analyse,backup` need a file allowance of at least one and enough bytes for the complete output. For example, the following command limits the partition image to 8 GiB.

```sh
rescue testdisk-copy disk.img 'partition_i386,advanced,2,copy' -o /mnt/recovery/slot2.dd --max-files 1 --max-output-bytes 8589934592
```

Supply the output path explicitly. The exporter stages the data in the destination directory, checks the source again and publishes the new file without overwriting an existing entry. A read error, cancellation or detected source change before publication discards the staged file. Use [acquisition](acquire.md) for bad-sector logging or resume. The JSON summary gives the absolute source byte offset, byte count and SHA-256 of the exported stream.

## Inspect headers

- On ext2/3/4, `superblock` probes the conventional TestDisk positions for 1, 2, 4 and 64 KiB blocks. It returns at most ten records in physical order. Each must fit the slot and pass geometry, group placement and applicable checksum checks. An old filesystem can leave valid records behind. Compare the reported UUIDs. The `sector` field uses 512-byte units relative to the partition, `block` uses filesystem blocks, and `offset` is an absolute byte address. Use [ext-superblocks](ext-search.md) for custom layouts or a wider search.
- On HFS, HFS+ and HFSX, `superblock` compares the two 512-byte volume headers. At least one header must identify the volume and match its length. This checks header geometry only.
- `boot` checks FAT12/16 boot geometry or compares FAT32, exFAT and NTFS boot records using the [boot metadata checks](boot.md). Select the exact volume with its logical sector size. At least one supported record must validate. FAT32 uses the declared backup position and compares three sectors, ignoring the mutable free-count and next-free hints. exFAT compares twelve sectors per copy. NTFS compares the first and last sectors.
- Append `dump` to `boot` or an HFS `superblock` query for a hex dump. JSON rows contain `offset` and `hex` for each 512-byte chunk. A final summary reports each header's absolute byte address and validity, plus the comparison result when a backup exists.

## Compare with upstream

Run `cargo test --test testdisk_advanced` for portable fixtures. Set `REFERENCE_BIN` to the absolute directory containing a noninteractive build of TestDisk. With `mkfs.ext2`, `mkfs.ext3`, `mkfs.ext4`, `mkfs.fat`, `mkfs.exfat` and `mkfs.ntfs` on PATH, run `cargo test --test testdisk_advanced -- --include-ignored`. The comparisons use temporary images, check healthy and damaged metadata, and compare a 32 MiB partition export byte for byte.
