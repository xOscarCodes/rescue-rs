Rescue 0.5.1 improves recovery when sectors of one file are scattered across a disk image. Use `--fragments` with the CLI or **Reassemble fragmented files** in the desktop app. The CLI includes the [local MCP server](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.1/docs/mcp.md) for AI clients.

### Choose a download

| System | Desktop only | CLI with MCP | Full kit |
| --- | --- | --- | --- |
| Windows x86-64 | `rescue-desktop-v0.5.1-windows-x86_64.exe` | `rescue-v0.5.1-windows-x86_64.exe` | `rescue-v0.5.1-windows-x86_64.zip` |
| macOS 12+, Intel and Apple silicon | `rescue-desktop-v0.5.1-macos-universal-….zip` | `rescue-v0.5.1-macos-universal-…` | `rescue-v0.5.1-macos-universal-….zip` |
| Linux x86-64 | `rescue-desktop-v0.5.1-linux-x86_64` | `rescue-v0.5.1-linux-x86_64` | `rescue-v0.5.1-linux-x86_64.tar.gz` |

The full kit includes both apps, a 16 MiB sample with 13 known files, the guide, license notices and corresponding source. Extract the Mac desktop ZIP to keep `Rescue.app` together. Standalone Unix binaries may need `chmod +x`. The Windows desktop needs WebView2. On Linux use Ubuntu 24.04 or a compatible system with GTK 3, WebKitGTK 4.1 and Ayatana AppIndicator.

[Check SHA-256 and GitHub build provenance](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.1/docs/downloads.md) before launch. The Windows binaries have no Authenticode signature. GitHub verifies the release workflow identity independently of any operating system publisher check.

### What changed

- JPEG recovery can follow a split coding table and test more sector orders. The decoder reuses failed attempts for identical data and checks competing source locations individually.
- PNG, Ogg and supported stored gzip and ZIP records can use [a wider checksum search](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.1/docs/scatter-crc.md). Fragment recovery still has [distance, format and work limits](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.1/docs/fragments.md#limits-and-cost).
- The Linux [comparison](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.1/docs/permutations.md) recovered all 240 four-sector arrangements with fragment search, up from 102 in 0.5.0. Another 60 placements on pseudorandom data matched exactly. The tests reuse five small originals. They do not measure recovery rates on failing drives.
- [Filesystem comparisons](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.1/docs/filesystem-comparison.md) now include exFAT at three cluster sizes. All 63 files matched their originals, including 20 deleted entries. The [MCP checks](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.1/docs/mcp.md#check-repairs-with-independent-tools-on-linux) cover scan cancellation and GPT, FAT32 and NTFS repairs on copies.

### Recovery limits

Preserve the original and recover to separate storage. [TestDisk and PhotoRec coverage](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.1/docs/parity.md) is incomplete. Arbitrary fragmentation, external journals, ext4 fast commits, some script commands and specialized variants remain unsupported. Of 347 selectable format keys, 98 rely on estimated endings and 67 use estimates for some variants. A matching output digest cannot establish that a recovered file was originally intact.
