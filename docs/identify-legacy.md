# Additional fidentify labels

[`src/identify/legacy.rs`](../src/identify/legacy.rs) handles a subset of
upstream headers after the normal readers decline a file at byte zero.
The result supplies only the family and extension. It provides no file
length or integrity rating and adds no signatures to carving. This matters
for false positives. For example, a six-byte little-endian PCAP prefix
alone can earn the upstream label even when the file contains no packets.

The code follows the label decisions in the TestDisk revision pinned in
[NOTICE](../NOTICE). The following table describes the fallback in checked
mode. Without checks the fallback uses the header tests and skips the
size, record and footer tests.

| Selector | Behavior that affects the label |
| --- | --- |
| `axp` | The 112-byte UTF-16LE Pinnacle Studio header wins over the shorter XML prefix. A checked match needs the closing VFNGDocument tag and CRLF in UTF-16LE. If the footer is missing, the check fails without retrying XML. |
| `che` | The C block walker always returns an offset at least as large as its minimum even on a short first block, so only its header affects the label. |
| `exr`, `lz`, `lzo`, `pcap`, `plist` | Exact registered prefixes. The upstream handlers install no file or data check in this context. |
| `fbx` | Upstream leaves inputs of at most 237 bytes unchanged. For longer inputs it searches for eleven zeros through the 4 KiB page containing the byte before the final 237 bytes. |
| `fds`, `nes` | Compare the available length to the header-derived side or ROM sizes plus the 16-byte header, using the upstream byte counts. |
| `flac` | Walk metadata headers, reject reserved type 127 and enforce the first size plus four bytes. The C callback allows a chain without a final metadata block. |
| `ogg` | Walk page lacing tables and reject pages whose declared span exceeds the view. A Theora marker at offset 28 or 120 gives `ogv`. |
| `tar` | Both registered ustar markers need the upstream checksum-field ending. The C digit predicate accepts every byte, and the check never recalculates a checksum. |
| `tx?` | The Rust family is `fasttxt`. The supported HTML and MOL2 prefixes already satisfy the ten-byte text check. The UTF-16LE XML prefix has no further check and remains eligible when this selector is used alone. |
| `vault` | Look for the four hyphens and NUL in the 29-byte terminator. Without a terminator, only a length aligned to a 64 KiB block satisfies the upstream size check. |

The helper reads up to 265 bytes for the initial match. Longer checks
use 64 KiB chunks with at most 281 bytes of lookahead. All reads stay
inside the caller's view and share its probe budget. Missing input can
produce different labels from C when a padded callback buffer would supply
bytes beyond EOF. For example, checked FLAC needs all four initial metadata
header bytes, and a footer must be present in the view. Header labels do
not validate payloads or imply that a file is safe to open.

## Reproduce the label comparisons

Use a trusted build of the pinned revision and set `REFERENCE_BIN` to the
directory containing its `fidentify` executable.

```sh
REFERENCE_BIN=/path/to/testdisk/src cargo test --locked --lib identify::legacy:: -- --include-ignored
```

All 134 Linux comparisons matched. The test runs 61 nonempty samples with
the corresponding selector, both with and without `--check`. These include
19 registered headers padded to 64 KiB, 19 one-byte signature mutations,
and 23 additional cases covering size thresholds, reserved fields, Theora
offsets, cross-block records and footers, and the AXP/XML overlap. For the
two AXP samples the test also compares `+tx?`, both selectors together,
and unrestricted identification in both modes. It compares public labels,
including unknowns. It does not compare reported sizes, dates or other
formats competing in the main catalog.
