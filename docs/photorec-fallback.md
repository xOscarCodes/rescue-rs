# PhotoRec carving fallback

Use `--photorec-compat` on `scan` or `recover` to include the extended catalog, original upstream suffix spellings and these additional estimates. This is opt-in. The CLI, desktop, Rust library and [local MCP](mcp.md) share the same scan engine. Check the [isolated carving comparison](carving-comparison.md) before using these extra results.

```sh
rescue scan disk.img --photorec-compat --formats ogg,flac,tar
rescue recover disk.img --photorec-compat --formats ogg,flac,tar -o /mnt/recovery/estimates
rescue verify /mnt/recovery/estimates
```

Rust callers can set `Options.photorec_compat`. Keep the same mode when continuing a saved scan. The standalone identification commands retain their own checks. The fallback never resolves an ambiguous fragment search.

The [fallback reader](../src/compat.rs) covers the 19 registrations that
only PhotoRec saved in the [0.5.0 carving comparison](carving-comparison.md).
It also recognizes the two other HTML doctype registrations handled by the
same callback. See the [pseudorandom comparisons](registration-probes.md) for additional checks, including encrypted RAR headers, text variants and XZ footers. The structured reader gets the first attempt. Every result
from the fallback has **estimated** integrity, including results with a
calculated length. A matching header alone can leave unrelated data or
padding in an estimate.

The reader checks the built-in family, offset and magic against the source
again. It excludes custom signatures. It uses the supplied view, shares its
read budget and cancellation state, and limits each candidate to 16 MiB.
The scanner can supply a shorter view when it finds the next header.

## What the checks do

| Inventory index | Family | Fallback boundary |
| --- | --- | --- |
| 56 | CHE | Start at byte 25, walk 28-byte record headers and their declared payloads, and include a final `ConnectionInfo` record. An empty chain can yield just the header. |
| 132 | EXR | Require the version byte and at least 32 bytes. Keep the available range. |
| 140 | FBX | Search backward for eleven zero bytes using PhotoRec's 4 KiB search boundary. Include up to 237 more bytes. Views of at most 237 bytes keep their length. |
| 144, 331 | FDS, NES | Use the disk side count or the two ROM counts from the header. Zero counts yield 16 bytes. Reject lengths beyond the view. |
| 150–151 | FLAC | Walk metadata sizes, reject reserved type 127 and enforce PhotoRec's minimum of four bytes plus the first metadata length. The final metadata flag ends validation. The estimate still spans the available range. |
| 256, 268, 344–345, 355 | LZIP, LZOP, little-endian PCAP, binary plist | Keep the available range after the full registered magic. |
| 336 | Ogg | Sum page headers, segment tables and payload lengths. Require counted pages to fit. The Theora marker at byte 28 or 120 gives `ogv`. |
| 453–454 | TAR | Check POSIX or GNU magic, a 512-byte minimum and the checksum field terminator. PhotoRec's permissive digit tests accept arbitrary bytes. No checksum is verified. |
| 538–540, 562 | HTML, MOL2 | Apply the upstream text byte exclusions and ten-byte rule for a final block. HTML also checks byte 14 and looks for a closing tag followed by line breaks. |
| 557 | UTF-16LE XML | Keep the available range after the registered declaration prefix. |
| 733 | Vault | Include the first matching 29-byte identifier suffix. Without a terminator, keep the available range. |

## Comparison with the pinned build

On Linux the direct reader test agreed with the [pinned PhotoRec
build](comparison/versions.json) on **76 generated images**. In 73 cases
the suffix and every selected byte agreed. Both rejected the other three
probes, which had a reserved FLAC block type, an invalid TAR checksum
terminator or a zero byte after the HTML doctype prefix.

Each image places a control PNG at byte 512, the candidate at byte 4,096
and a second PNG at the intended boundary. All 19 registrations were
tested with gaps of 1,024, 4,608 and 131,584 bytes from candidate start
to the second PNG. Additional cases vary record sizes, Ogg segment tables
and lookahead, Theora offsets, text endings and markers split across reads.
The reference test checks both saved PNGs and the candidate output.
It calls the Rust fallback on the bounded candidate directly, including
examples where the structured parser could succeed. It does not measure
end-to-end scanner selection or recovery rates on real media.

Run the local checks with `cargo test --lib compat`. To include the external
comparison, use a trusted build of the [revision in NOTICE](../NOTICE).
The Linux reference executable used here had SHA-256
`2fc4a77cf464b3038135bcaf08fe8d61edc49ee5ea75eee8733eda193a1b31bb`.

```sh
REFERENCE_BIN=/path/to/testdisk/src cargo test --lib compat -- --include-ignored
```

## Known differences

The fallback models PhotoRec data checks with 512-byte blocks. Ogg waits
for more than 282 bytes of lookahead to examine another page. Text and
FLAC also depend on the final block boundary. PhotoRec with a different
block size can choose a different length.

Two separate experiments illustrate limits outside the 76 cases above.

- PhotoRec saved 759 bytes for a 512-byte FBX candidate ending in zeros
  before a PNG. The C footer search and output resize added padding beyond
  the available candidate. The Rust reader requires actual footer bytes
  and keeps at most the 512 source bytes. It also avoids padding truncated
  CHE records and partial sectors.
- PhotoRec treated a PNG immediately after a 512-byte TAR header as archive
  content. Its scanner suppresses a new header in the sector immediately
  following a TAR header. The Rust callback respects a supplied 512-byte
  boundary. The compatibility scanner applies that suppression for a pending
  TAR estimate by default. Use `--embedded` to include such headers.
