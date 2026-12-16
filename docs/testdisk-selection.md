# Temporary TestDisk partition selections

Use a [TestDisk script](testdisk-cmd.md) to try a type on **one existing slot** or to select **one missing volume with known boundaries**. End the script after the selection to preview the layout. The preview is a Rust extension. It shows the temporary row, offsets, sizes and any table warnings. A type hint describes what you requested. It does not prove that the filesystem is present.

```sh
rescue --json /cmd disk.img 'partition_i386,advanced,2,type,0c'
rescue /cmd disk.img 'partition_i386,advanced,2,type,0c,boot,list'
rescue /cmd disk.img 'partition_mac,advanced,addpart,s,2048,S,4095,T,83'
rescue /d /mnt/recovery/volume.dd /cmd disk.img 'partition_mac,advanced,addpart,s,2048,S,4095,T,83,255,copy'
```

The last example copies 2,048 sectors, from byte 1,048,576 through byte 2,097,151 inclusive at the default sector size. Use a fresh destination on separate storage. Each invocation opens the source read-only and discards its temporary layout at the end. A later command sees the original table.

## Change the type hint on an existing slot

Use `advanced,SLOT,type,HEX` with an explicit partition selector. Supply the original decimal slot number. MBR logical partitions start at 5, Sun slices start at 0 and `partition_none` uses 255 for the whole image. A missing or ambiguous slot fails. The type leaves the selected offset, size, label and slot intact.

The type is one or two hexadecimal digits, optionally prefixed by `0x`. The meaning depends on the table. These examples also apply to the `T` field of `addpart`.

| Selector | Example values |
| --- | --- |
| `partition_i386` | `01` FAT12, `06` FAT16, `0b` or `0c` FAT32, `07` NTFS or exFAT, `83` Linux, `af` HFS |
| `partition_mac` | `0d` FAT32, `83` Linux, `af` HFS |
| `partition_sun` | `83` Linux |
| `partition_xbox` | `01` FATX for preview or raw copy |
| `partition_gpt`, `partition_none` | `05` exFAT, `06`–`08` ext2–4, `0a`–`0c` FAT12–32, `12` HFS+, `22` NTFS, `26`–`28` ReiserFS 3 |

For GPT and whole images, [chgtype.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/chgtype.c) uses the [`upart_type` filesystem index](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/common.h#L246). A GPT preview preserves the original type GUID. Rescue rejects undefined indices, zero, extended containers, protective MBR, the Apple map type and the Sun whole-disk type. Humax lacks a scripted type setter.

## Add a temporary range

Supply **all** the fields below exactly once, in any order. Both endpoints are inclusive. Coordinates are unsigned decimal numbers. Use `geometry,N,4096` before `advanced` for 4 KiB logical sectors. A range must fit in complete sectors and start after sector zero.

| Selector | Fields after `advanced,addpart` | Interpretation |
| --- | --- | --- |
| `partition_mac` | `s,64,S,127,T,83` | Logical sectors, starting at byte 4096 or later |
| `partition_xbox` | `s,64,S,127,T,01` | Logical sectors, starting at byte 2048 or later |
| `partition_gpt` | `s,64,S,127,T,08` | Logical sectors and a filesystem hint, with no new GUID |
| `partition_i386` | `c,2,h,0,s,1,C,3,H,3,S,8,T,83` | Start and end cylinder, head and sector |
| `partition_sun` | `c,2,C,3,T,83` | First and last full cylinders |

For Intel and Sun, cylinders and heads start at zero and sectors at one. Set `geometry,H,4,S,8` before `advanced` to make the last two examples select sectors 64 through 127. Intel defaults to 255 heads and 63 sectors per track. Sun requires both geometry fields. Use verified geometry for your image.

The added row uses TestDisk's temporary order **255**. Include `,255` before the action to select it explicitly. [Advanced](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/adv.c#L520) returns to the first row after an addition. Rescue refuses an implicit action if an existing row comes first. It also rejects an occupied slot 255, overlapping entries, extended container space, GPT metadata, hybrid GPT layouts and a detected table of another kind. When no table survives, preview the bounds and verify them independently.

### Differences from the pinned C implementation

The [script dispatcher](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/addpart.c) supports several architectures. At [the pinned revision](../NOTICE), only Mac and Xbox produced nonempty temporary partition images in the comparison tests. Rescue marks the following ranges as **Rust extensions** in the preview.

- [Intel](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/parti386.c#L1405) parses CHS fields without assigning the new byte offset and size. The slot remains absent. Rescue converts both coordinates and accepts the final sector of a track.
- [GPT](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/partgpt.c#L404) logs the filesystem hint but leaves the GUID unused, so no slot is inserted. Rescue exposes only the requested extent and hint.
- [Sun](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/partsun.c#L293) creates a zero-byte image in the test. Rescue measures the specified cylinders.

File listings can also differ. On the Mac FAT32 test volume, `T,0d` sets the [Mac partition type](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/partmac.c#L361). The [C directory reader](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/fat_dir.c#L386) checks a separate filesystem field, takes the FAT12/16 path and reports an empty root. Rescue reads the FAT32 root cluster from the volume metadata and lists both the live and deleted file on that fixture.

## Use and verify the selection

Append one read-only Advanced action or export, including `copy`, `list`, `list,filecopy`, `undelete,allundelete`, `boot`, `boot,list` or `superblock`. Raw copies use exactly the selected range. Filesystem actions require a compatible reader and independently validated metadata. Backup-based listing still requires the correct boot type, volume geometry and a unique usable backup. Temporary selections cannot drive repairs, backup logs or partition table writes.

Library callers can inspect `Command::selection` after parsing. `Selection::Add` records inclusive LBAs. A preview returns `Report::Layout` with no backup digest. Use `selection: None` for ordinary hand-built commands.

Run `cargo test --locked --test testdisk_selection` for the [portable cases](../tests/testdisk_selection.rs). To compare with C, set `REFERENCE_BIN` to the absolute directory containing the pinned noninteractive TestDisk executable, put `mkfs.fat` and `mcopy` on PATH and append `-- --include-ignored`. The tests compare partition bytes, selected labels and a FAT listing on disposable files. They also check the three documented extension cases.
