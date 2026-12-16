# TestDisk recovery commands

Use `testdisk` to inspect a stable image. For an export, supply `testdisk-copy` and a new destination on a separate drive. These examples show alternatives. Choose a slot that exists in the image.

```sh
rescue --json testdisk disk.img 'partition_gpt,analyse,search'
rescue --json /cmd disk.img 'partition_i386,advanced,2,superblock'
rescue /cmd disk.img 'partition_gpt,advanced,3,boot'
rescue testdisk-copy disk.img 'partition_gpt,advanced,3,boot,backupntfs' -o /mnt/recovery/repaired.img
rescue /d /mnt/recovery/partition.dd /cmd disk.img 'partition_gpt,advanced,3,copy'
rescue /cmd disk.img 'partition_gpt,advanced,3,list,recursive,fullpathname'
rescue testdisk-copy disk.img 'partition_gpt,analyse,backup' -o /mnt/recovery/layout.log
rescue /d /mnt/recovery/tree /cmd disk.img 'partition_gpt,advanced,3,list,filecopy'
rescue testdisk-copy disk.img 'partition_gpt,advanced,3,undelete,allundelete' -o /mnt/recovery/deleted --max-files 1000 --max-output-bytes 2147483648
rescue verify /mnt/recovery/deleted
```

The `/cmd` alias selects the read-only command. `/d PATH /cmd` selects an export or a [PhotoRec recovery](photorec-cmd.md) according to the script. Use a **new file** for a partition image, repaired whole image or [partition backup](backup.md) and a **new directory** for a filesystem export. `backup,search` records the on-disk table before any inferred partitions. The program never writes a table or boot sector into the source.

The [MCP tools](mcp.md) are `rescue_testdisk` and `rescue_testdisk_copy`. Library callers use `rescue::testdisk_cmd::parse(script)?` and check `needs_output()` before calling `execute`. Parsing performs no I/O. Execution holds one open image and confines filesystem reads to the selected volume. A visitor receives listing and copy records, superblock hits, optional header dumps or image progress. The caller supplies a cancellation token.

For `-lu`, `/list`, `/backup` and `/saveheader` see [classic arguments](aliases.md). To try a different type or preview a range before copying it, see [temporary selections](testdisk-selection.md).

## Supported scripts

| Script | Requested operation |
| --- | --- |
| `analyse` | Inspect the detected partition table |
| `partition_gpt,analyse,search` | Include the deeper search |
| `partition_i386,analyse,backup,search` | Save the MBR partition layout and include the deeper search |
| `partition_i386,delete` | Clear the four MBR slots on a new disk image |
| `partition_i386,mbr_code` | Restore the TestDisk BIOS bootstrap on a new disk image |
| `partition_i386,analyse,search,write` | Reconstruct an empty MBR table on a new disk image |
| `partition_gpt,analyse,search,noconfirm,write` | Rebuild a lost GPT or restore one missing copy on a new disk image |
| `geometry,N,4096,analyse` | Use 4096-byte logical sectors |
| `partition_i386,advanced,2,type,0c,boot,list` | Try a FAT32 type hint on slot 2 without editing its entry |
| `partition_mac,advanced,addpart,s,2048,S,4095,T,83,255,copy` | Save a temporary partition spanning sectors 2048 through 4095 |
| `partition_i386,advanced,2,copy` | Export the raw bytes of MBR slot 2 to one file |
| `partition_gpt,advanced,3,superblock` | Locate ext superblocks or compare HFS volume headers |
| `partition_none,advanced,boot,dump` | Inspect FAT, exFAT or NTFS boot records and print their bytes |
| `partition_none,advanced,boot,list` | List FAT or NTFS files with a validated boot record |
| `partition_none,advanced,boot,backupfat` | Restore the FAT32 primary from its backup in a new image |
| `partition_gpt,advanced,3,superblock,originalhfsp` | Restore the alternate HFS header from the primary in a new image |
| `partition_i386,advanced,2,boot,rebuildbs,write` | Reconstruct missing FAT or NTFS boot metadata in a new image |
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
  optional `search`. A [table change](#change-a-partition-table-or-bootstrap-on-a-copy) needs an explicit table selector and its own output.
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
- `boot,list` accepts the same options as `list`. It uses the validated
  primary boot record when possible. If only a FAT32 or NTFS backup survives,
  the reader supplies those bytes in memory while browsing or copying files.
  Use [filesystem backup access](fs-backup.md) for exFAT. Neither a raw
  partition export nor ordinary `list` uses this substitution.

Tokens are case-sensitive. The parser rejects empty tokens, spaces, non-ASCII
characters, control characters, scripts over 65,536 bytes, extra actions,
paths and commands that modify the source. Unsupported suffixes invalidate
the entire plan.

## Change a partition table or bootstrap on a copy

Each of these scripts writes a **new, full-length raw image**. Use `testdisk-copy` or `/d FILE /cmd`, with an allowance of at least one file and the entire logical byte length. MCP clients need the `rescue_testdisk_copy` tool and a write grant. Read-only invocations fail before opening the image. Keep the original offline and choose an unused output path on separate storage.

The [legacy MBR checks](mbr-ops.md) apply to both of the following independent operations. They require a signed, nonempty, unambiguous MBR and reject GPT, competing labels, overlapping volumes and invalid extended chains.

```sh
rescue testdisk-copy disk.img 'partition_i386,delete' -o /mnt/recovery/no-table.img
rescue /d /mnt/recovery/code.img /cmd disk.img 'partition_i386,mbr_code'
```

- `delete` zeros bytes 446–509. Logical volumes lose their links. The contents, including extended boot records, remain on the disk image. Clearing a table cannot sanitize a disk.
- `mbr_code` replaces bytes 0–439, including any custom loader, with the pinned TestDisk BIOS bootstrap. The program never runs that code. Both commands preserve the disk identifier, signature and all bytes outside the stated range.

For a lost table, check the deep scan first. Verify the volume starts, lengths and contents independently. For example, to recover a missing MBR on a copy and inspect the result, use the following commands.

```sh
rescue testdisk disk.img 'partition_i386,analyse,search'
rescue testdisk-copy disk.img 'partition_i386,analyse,search,write' -o /mnt/recovery/table.img
rescue inspect /mnt/recovery/table.img
```

The final `write` and the separate destination request publication. An optional `noconfirm` immediately before `write` preserves all checks. A table write cannot be combined with `backup`. Run a separate backup first if a table survives.

The writer checks for competing tables and uses the full deep scan. It accepts two cases.

1. For a **lost table**, choose `partition_i386` or `partition_gpt`. The four old slots must be zero and the signature must be absent (zero) or valid. New GPT headers and entry arrays also require zeroed space at both ends. Every candidate must have a supported primary record and an aligned, in-bounds extent. Warnings, overlaps, unknown lengths, backup-only findings and unsupported candidates stop the operation. FAT12/16/32 needs two matching tables and a successful live directory and allocation check. FAT32, exFAT and NTFS require both boot copies to validate and agree under the header comparison rules. Ext2/3/4 requires matching primary superblock geometry and any applicable checksum. These checks cannot prove that every original volume was found.
2. For a **single surviving GPT copy**, use `partition_gpt`. The validated GPT supplies the slots, identifiers, labels and boundaries. A standard protective MBR must cover the disk. Additional deep-scan candidates, other warnings, divergent valid copies and an already intact pair prevent publication.

New MBR tables contain one to four primary volumes in disk order. The first is active, with translated geometry of 255 heads and 63 sectors per track. Reconstruction preserves existing bootstrap bytes. A new GPT supports up to 128 volumes and generates fresh identifiers. Inferred boundaries omit old padding. Review [explicit reconstruction](mbr.md) for logical partitions, selected backup records or custom types, and [manual layouts](manual-layout.md) for independently verified bounds. **Do not boot an untrusted image.**

The JSON summary and Rust `Report::Table` include `change` (`delete`, `mbr_code` or `write`), `scheme`, the output size in `bytes`, the resulting data partition count in `partitions` and a `detail` message.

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

## Repair a whole-image copy

Check `boot` or `superblock` first. Use the exact volume length, excluding partition padding. For NTFS include the backup at the end. Select the correct sector size with `geometry,N` if it differs from 512. Each repair needs a new file and an allowance of at least one file and **the entire logical image size**, even when you select a single partition. An EWF input produces a raw image. Bytes outside the chosen volume stay unchanged.

In the following table the command names the **donor**. The direction must match the independently validated metadata. The program rejects mismatched filesystems, competing donors, no-op repairs and an invalid or missing donor. Use a separate invocation for each operation. A single valid standard GPT copy can supply the slot bounds. Conflicting GPT copies, overlapping MBR volumes and other partition table warnings prevent scripted repairs. Inspect the layout and confirm the bounds independently.

| After `advanced` and the optional slot | Copy primary to backup | Copy backup to primary |
| --- | --- | --- |
| FAT32 | `boot,originalfat` | `boot,backupfat` |
| exFAT | `boot,originalexFAT` | `boot,backupexFAT` |
| NTFS | `boot,originalntfs` | `boot,backupntfs` |
| HFS, HFS+ or HFSX | `superblock,originalhfsp` | `superblock,backuphfsp` |

The [boot repair checks](boot.md) also apply here. FAT32 selects a self-identifying backup, including reserved positions beyond sector 31, and repairs only eligible damaged sectors. If the boot sectors are identical, one side may still have a uniquely repairable FSInfo or third sector. Intact FSInfo allocation hints stay separate. exFAT restores the entire 12-sector region and retains identifiable primary status flags and usage. NTFS restores one logical sector. The optional NTFS spelling `boot,noconfirm,backupntfs` or `boot,noconfirm,originalntfs` preserves all checks. [HFS repair](hfs-repair.md) validates allocation and tree metadata in addition to the header.

Three further commands use separate evidence.

- `advanced,boot,repairmft` repairs a uniquely damaged [NTFS mirrored prefix](mft.md). The two 512-byte boot headers must agree. The larger of four FILE records and one cluster defines the mirrored span.
- `advanced,boot,repairfat` checks both FAT12/16/32 tables against the live tree and applies only [unambiguous mirror repairs](fat-rebuild.md).
- `options,expert,advanced,boot,initroot` initializes an **empty** [FAT12/16 fixed root](fat-root.md) only when no directory records remain. This cannot restore filenames or relink orphaned chains. Put `options,expert` after any geometry settings. It applies only to this operation.

For example, after verifying the slot and the donor, create a new copy and check its boot records.

```sh
rescue testdisk-copy disk.img 'partition_i386,advanced,2,boot,originalfat' -o /mnt/recovery/fixed.img --max-files 1 --max-output-bytes 8589934592
rescue testdisk /mnt/recovery/fixed.img 'partition_i386,advanced,2,boot'
```

The operation holds the image open read-only through staging and validation. Before publication, an I/O error, detected source change, failed read-back, cancellation or destination collision prevents publication. Keep the original. A successful metadata repair cannot prove that files survived or that an image is safe to boot.

The JSON summary and Rust `Report::Repaired` include the command in `repair`, total bytes in `bytes`, the volume's absolute `offset` and `length` in bytes, and a `detail` message. HFS reports the entire output's `sha256`. NTFS MFT repairs include the pre-repair comparison in `mft`.

## Reconstruct missing boot records

If neither boot record survives, an MBR entry can still indicate which reconstruction to try. Verify the volume boundaries and logical sector size independently. For example, to reconstruct the filesystem in MBR slot 2, then list it, use the following commands.

```sh
rescue testdisk-copy disk.img 'partition_i386,advanced,2,boot,rebuildbs,write' -o /mnt/recovery/rebuilt.img
rescue testdisk /mnt/recovery/rebuilt.img 'partition_i386,advanced,2,list'
```

The script requires an MBR layout without warnings, including no overlapping data partitions. It accepts primary and logical slots. The following MBR types select the reconstruction and constrain the result.

| Type codes (hex) | Additional evidence |
| --- | --- |
| `01`, `11` | FAT12 with matching allocation tables and directory evidence |
| `04`, `06`, `0e`, `14`, `16`, `1e` | FAT16 with matching tables and directory evidence |
| `0b`, `0c`, `1b`, `1c` | FAT32 with matching tables and a verified root |
| `07`, `17` | NTFS with matching MFT records, volume extent and directory index evidence |

The type alone cannot establish a filesystem. A surviving exFAT backup, for example, blocks NTFS reconstruction even in type `07`. A failed check ends the operation. For GPT slots and standalone volumes, use [rebuild-fat](fat-rebuild.md) or [rebuild-ntfs](ntfs-rebuild.md) with independently verified bounds.

The final `write` token requests publication of the new raw image. The spelling `boot,rebuildbs,noconfirm,write` has the same behavior and safeguards. Bare `rebuildbs` and standalone `write` are unsupported. The report's `repair` field is `rebuildbs`. **Do not boot the result.** Reconstruction supplies filesystem access metadata and cannot recreate lost boot code.

## Compare with upstream

Run `cargo test --test testdisk_advanced --test testdisk_repairs --test testdisk_write` for portable fixtures. To include native checks, set `REFERENCE_BIN` to the absolute directory containing a noninteractive TestDisk build at the [pinned revision](../NOTICE). Ensure `mkfs.ext2`, `mkfs.ext3`, `mkfs.ext4`, `mkfs.fat`, `mkfs.exfat`, `mkfs.ntfs`, `ntfscp`, `mmd` and `mcopy` are on PATH.

```sh
cargo test --test testdisk_advanced --test testdisk_repairs --test testdisk_write -- --include-ignored
```

The reference changes only generated temporary images. The tests check header status, compare a 32 MiB partition export and compare complete repaired images for both directions of NTFS, exFAT and HFS header restoration. The pinned `thfs.c` reads one character too few from both HFS keywords and reports a trailing `p` after copying. The comparison checks this diagnostic and the resulting bytes. Rescue accepts only the full spellings.

The table tests compare complete images for `delete`, `mbr_code` and MBR reconstruction with a single aligned FAT12 partition and a surviving MBR signature. On GPT they compare slot, type, extent, filesystem and volume bytes and require both GPT copies to validate. Generated identifiers, labels and protective MBR CHS fields can differ.

Reconstruction tests compare the inferred placement and geometry fields for FAT12/16/32 and NTFS, then export a known file from each rebuilt Rust image and compare its contents. The generated OEM, boot code, legacy geometry and serial fields can differ. Use the noninteractive reference build for these searches because keystrokes can interrupt cluster discovery.

For the other repair comparisons, also set `REFERENCE_REPAIR_BIN` to the directory containing TestDisk built with ncurses and NTFS-3G. This build enables confirmation prompts and the associated C writes for FAT32, MFT and FAT12 root recovery. The tests answer the prompts on private copies and check the full byte streams.
