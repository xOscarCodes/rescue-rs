# AVCHD metadata boundaries

The extended catalog recognizes four version 0100 signatures under three keys. A structural result ends at the last declared section, excluding any unreferenced trailing padding. Each section has a big-endian length and must fit inside the candidate without overlapping its predecessor. Gaps between sections are allowed.

| Key | Signature | Checks |
| --- | --- | --- |
| `bdm` | `INDX0100` | Application information, first playback and top menu object types, and the number of 12-byte titles |
| `bdm` | `MOBJ0100` | Movie object records and 12-byte navigation commands |
| `mpl` | `MPLS0100` | Play items, clip IDs, stream table sizes, subpath sizes and 14-byte playlist marks |
| `cpi` | `HDMV0100` | Clip information, time sequences, program streams, entry point map ranges and an empty ClipMark section |

An optional extension directory must point to ordered, nonoverlapping payloads. Its final entry must reach the declared end. The parser skips vendor payload contents. It does not verify playback, referenced files or checksums. Unsupported or inconsistent layouts keep the original estimate. The parser limits movie objects, playlist items plus subpaths, and program streams to 4,096 each.

Run `cargo test --lib boundaries::disc` to check generated samples, truncation, inconsistent sizes, trailing bytes and cancellation. The layouts were checked against VideoLAN libbluray 1.3.4's navigation and movie object readers. Libbluray also opened the generated samples, reporting unknown vendor IDs on the synthetic extension.
