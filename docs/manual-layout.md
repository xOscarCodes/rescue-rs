# Write a complete partition layout to a new image

Use `write-layout` when you know the partition boundaries independently, including for an unknown filesystem or a damaged boot sector. Review a deep scan and any saved partition records first. The command trusts the supplied geometry and type. Even a structurally valid table can describe the wrong data.

```sh
rescue inspect disk.img --deep --sector-size 512
rescue write-layout disk.img --map plan.json --sector-size 512 -o proposed.img
rescue inspect proposed.img --sector-size 512
```

Supply a **complete** table. Existing entries omitted from the plan disappear from the new table. The command opens the original image and plan read-only. Allow space for a full raw copy and keep both inputs stable. No partition data moves or resizes. Review the recovered content independently before relying on the layout.

## Plan format

Use a UTF-8 JSON object of at most 256 KiB. Choose one lowercase `scheme` and a nonempty `partitions` array of named objects. Unknown, repeated or scheme-inappropriate fields are errors. Both `offset` and `size` are required unsigned integer **byte** counts. Offset is absolute from the start of the image. Size is the number of bytes to include. Supply the logical sector size separately with `--sector-size` (512 by default, also 1024, 2048 or 4096).

Image length, offsets and sizes must be sector multiples. The writer sorts entries by offset and rejects empty ranges, overlaps, addresses outside the image and any partition intersecting the new table's metadata. The examples assume a disk of at least 32 MiB. Replace their values with your own verified ranges.

### DOS / MBR

```json
{
  "scheme": "mbr",
  "partitions": [
    {"offset": 1048576, "size": 8388608, "type": "07", "active": true},
    {"offset": 10485760, "size": 8388608, "type": "83", "logical": true},
    {"offset": 20971520, "size": 4194304, "type": "82", "logical": true}
  ]
}
```

Use two hexadecimal digits for `type`, optionally prefixed by `0x`. Types `00`, `05`, `0f`, `85` and `ee` are reserved. Both booleans default to false. At most one primary may be active. The writer reserves sector zero and limits addresses to 32-bit LBAs. GPT header signatures at supported sector sizes and protective MBR entries block this operation.

There are four primary slots. A single extended container occupies one slot if the plan includes logical partitions. Up to 512 logical partitions must form a consecutive group in disk order. Each needs a free preceding sector for its EBR. The writer checks this space against selected and surviving partitions and accepts only a blank sector or a matching existing EBR. See [MBR placement rules](mbr.md). Changes are confined to bytes 446 through 511 of sector zero and each chosen EBR.

### GPT

```json
{
  "scheme": "gpt",
  "partitions": [
    {"offset": 1048576, "size": 8388608, "type": "C12A7328-F81F-11D2-BA4B-00A0C93EC93B", "name": "EFI"},
    {"offset": 10485760, "size": 16777216, "type": "0fc63daf-8483-4772-8e79-3d69d8477de4", "name": "Data"}
  ]
}
```

Use a nonzero partition **type** GUID in hyphenated 8-4-4-4-12 form. Case is immaterial. An optional `name` occupies up to 36 UTF-16 code units. Control characters, directional formatting controls and path separators are rejected. Omitted names are empty on disk. Inspection may display a filesystem label in their place.

GPT supports 128 entries. The copy receives a protective MBR, two GPT headers and two 16 KiB arrays. With 512-byte sectors the first 34 and last 33 sectors are reserved. With 4096-byte sectors the counts are six and five. The writer keeps the original MBR bootstrap and disk signature, derives fresh disk and partition identifiers deterministically from the source digest and slot, and clears GPT attribute bits. References to old partition GUIDs may need updating outside this workflow.

## Verification

Before publishing, the writer compares the staged MBR and EBR bytes, parses the table, checks GPT CRCs and agreement between copies, and compares the resulting geometry, types and GPT names with the plan. A recognized filesystem claiming more space than its partition causes rejection. An unrecognized payload is allowed. Cancellation, detected input changes and an existing destination prevent publication.

Rust callers can use `disk::layout_from_file(image, map, destination, sector, cancel)` to obtain the verified `disk::Layout`. The scan-based `rebuild` command still requires a recognized filesystem at each selected offset.

Run `cargo test --no-default-features --test manual_layout` for portable round trips and invalid plans. Add `-- --include-ignored` with a version of `sfdisk` supporting `--sector-size` on PATH for independent reads of both schemes at 512 and 4096 bytes per sector.
