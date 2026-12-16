# Inspect a specific partition table

Use an explicit architecture to compare conflicting tables on a stable image. For example, a hybrid disk can have a valid GPT and a different set of Intel partitions at byte zero. Run both readers and compare their byte ranges before choosing a volume.

```sh
rescue inspect disk.img --architecture gpt
rescue inspect disk.img --architecture mbr --heads 16 --sectors-per-track 63
rescue --json inspect volume.img --architecture none --sector-size 4096
rescue inspect disk.img --architecture apm --deep
```

Inspection is read-only. The logical sector size defaults to 512 bytes and can be 512, 1024, 2048 or 4096. Pass the original sector size even when comparing CHS coordinates. The [MCP](mcp.md) tool `rescue_inspect` accepts the same choices through `architecture`, `sector_size`, `heads`, `sectors_per_track` and `deep`. Use the canonical names below with MCP and JSON.

| Architecture | CLI aliases | Result and slot numbering |
| --- | --- | --- |
| `auto` | | Default detection order. Preserves the chosen table's numbering. |
| `mbr` | `i386`, `intel`, `partition_i386` | Intel/DOS slots 1–4, then logical partitions from 5 in EBR traversal order. |
| `gpt` | `efi`, `partition_gpt` | EFI GPT entries from 1, including gaps in the numbering. |
| `apm` | `mac`, `partition_mac` | Apple Partition Map rows from 1, including map storage and free space. |
| `sun` | `partition_sun` | SPARC slices 0–7. |
| `humax` | `partition_humax` | Word-reversed slots 1–4. |
| `xbox` | `partition_xbox` | Original Xbox X, Y, Z, C and E boundaries, from 1. |
| `none` | `whole`, `partition_none` | One whole-image range at byte zero, PhotoRec order 255. |
| `bsd` | | Classic BSD disklabel, with a = 0, b = 1 and so on. |
| `solaris` | `vtoc` | Solaris x86 VTOC slices from 0. |

## Interpreting the result

- Automatic inspection tries a valid GPT first, then MBR. A protective MBR prevents automatic fallback to the [legacy readers](legacy.md). The remaining priority is APM, Sun, Solaris VTOC, BSD, Xbox and Humax. Upstream TestDisk's automatic heuristics can choose differently, particularly when a whole-image filesystem is present.
- Explicit selection runs only the requested table reader. Missing or invalid tables give an `unknown` scheme and a warning. A GPT with a failed primary can still use a validated backup. A disagreement between two valid copies produces a warning and shows the primary. MBR can show surviving entries alongside warnings about discarded rows.
- Forced MBR inspection shows in-bounds type `0xee` rows with source `protective MBR`. Treat these as GPT protection metadata. The filesystem probe skips them. A separate GPT inspection checks the headers and entry checksums. Normal automatic inspection omits the protective row.
- Whole-image mode reports the full nonempty image length even if filesystem metadata is missing or describes a shorter range. It warns when the filesystem would exceed the image. If the primary is unrecognized it checks FAT32 sector 6, exFAT sector 12, the final NTFS sector and conventional ext group 3 locations for 1, 2 and 4 KiB blocks. A backup must validate and locate a volume at byte zero. Empty images produce a warning and no row.
- `--deep` adds [volume candidates](deep-backups.md) independently of table selection, even when the chosen table is lost. A candidate at an existing start can supply missing filesystem evidence. Other candidates may overlap the whole-image range. Validate the evidence before exporting. Deep-only candidates have no `order`.

Offsets and lengths are absolute byte positions and byte counts. Geometry is optional display information. Heads must be 1–255 and sectors per track must be positive. Sun geometry can exceed 63 sectors per track. Cylinders and heads start at 0 and sectors at 1. An end address is the last sector touched, inclusive. The cylinder count rounds up to cover the input. A partial sector or cylinder never enlarges any byte range.

## Rust and PhotoRec selection

```rust
use rescue::{Cancel, disk::{self, Architecture}};
use std::{io, path::Path};

fn inspect_hybrid(path: &Path) -> io::Result<()> {
    let cancel = Cancel::default();
    let mut layout = disk::inspect_as(path, 512, false, Architecture::Mbr, &cancel)?;
    layout.set_geometry(16, 63)?;
    for p in &layout.partitions {
        println!("{:?} {} {} {}", p.order, p.offset, p.size, p.source);
    }
    Ok(())
}
```

`disk::inspect` is equivalent to `inspect_as` with `Architecture::Auto`. The library and CLI JSON omit `geometry` until requested. Its `ranges` correspond to the partitions in physical order. Each has `start_lba`, `end_lba`, `start` and `end` CHS coordinates and an `aligned` flag. Recalculate geometry after changing a layout. Code constructing these public structs directly must supply `Layout.geometry` and `Partition.order` or set each to `None`.

`disk::select_partition(path, sector_size, architecture, number, cancel)` selects by the stored order before any deep scan. `disk::default_partition(path, sector_size, architecture, cancel)` reproduces PhotoRec's initial choice. PhotoRec adds a synthetic whole disk to the physical list and takes the second row when present, otherwise the first. Usually this selects the first table entry by offset. A disk with no usable table defaults to the whole image. Explicit number 255 also selects the whole image, including when a large table has a slot 255. A missing explicit number returns an error to prevent a silent change of range.

**Check the source and bounds of a numeric MBR selection.** The flat inspector omits extended containers and their links. PhotoRec's selection list includes them. A link and the following logical partition can have the same number, in which case PhotoRec takes the first physical match. For example, number 6 can select an `EBR link` that begins one sector before logical volume 6 and extends beyond it. A primary extended slot returns `MBR extended container`. These ranges must fit the source and links must also fit the parent container. Use the inspected data volume's explicit byte offset and size to target that logical volume alone.

The reader limits an EBR chain to 512 sectors and the total layout to 4096 entries. It can reject inconsistent checksums, overlapping GPT or legacy entries and out-of-image ranges that C reports. BSD and Solaris VTOC are additional Rust choices. Geometry reporting does not emulate a disk resize, infer hardware geometry or alter table repair or backup operations.

## TestDisk command-line aliases

`rescue -l image.dd` and `rescue /list image.dd` display partition slots,
CHS coordinates and byte extents using the default geometry. `rescue -lu image.dd`
uses inclusive LBA endpoints and the number of sectors intersecting each byte
range. These aliases accept one explicit image and never enumerate hardware.
Use `rescue inspect image.dd --lba --sector-size 4096` for other sector sizes.
The `--json` form includes the normal geometry ranges and their alignment flags.
Use the exact byte extents to export an unaligned partition. The version aliases
`/v` and `/version` report the installed Rescue version.

## Verification

```sh
cargo test --locked --test architecture --test legacy --test boot --test ext_search --test backup
TESTDISK_BIN=/absolute/path/to/testdisk PHOTOREC_BIN=/absolute/path/to/photorec \
  cargo test --locked --test architecture -- --ignored
```

The [native comparison tests](../tests/architecture.rs) use noninteractive builds of the [pinned source](../NOTICE). They generate regular files in temporary directories and compare the files after each run. TestDisk 7.3-WIP agreed on the numeric `backup.log` ranges in 16 cases. The hybrid GPT, Intel and whole-image cases cover all four sector sizes, with Intel and whole-image CHS endpoints checked at 16 heads and 16 sectors per track. APM, Sun, Xbox and Humax use mixed legacy fixtures at 512 bytes per sector.

PhotoRec 7.3-WIP agreed on 30 `partition_info` offset and size pairs from eight `/logjson` sessions, including default selections, sparse entries, extended links, Sun slot zero and whole-disk selection. These comparisons cover partition interpretation. File carving, writes and interactive menus are outside their scope.
