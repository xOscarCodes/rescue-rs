Rescue 0.6.0 adds recovery from saved PhotoRec sessions, support for fragmented progressive JPEGs and multi-member ZIPs, and more ways to repair a damaged disk on a copy. The CLI includes a [local MCP server](https://github.com/xOscarCodes/rescue-rs/blob/v0.6.0/docs/mcp.md) with read-only access by default, explicit output grants, job progress and cancellation.

### Choose a download

| System | Desktop only | CLI with MCP | Full kit |
| --- | --- | --- | --- |
| Windows x86-64 | `rescue-desktop-v0.6.0-windows-x86_64.exe` | `rescue-v0.6.0-windows-x86_64.exe` | `rescue-v0.6.0-windows-x86_64.zip` |
| macOS 12+, Intel and Apple silicon | `rescue-desktop-v0.6.0-macos-universal-….zip` | `rescue-v0.6.0-macos-universal-…` | `rescue-v0.6.0-macos-universal-….zip` |
| Linux x86-64 | `rescue-desktop-v0.6.0-linux-x86_64` | `rescue-v0.6.0-linux-x86_64` | `rescue-v0.6.0-linux-x86_64.tar.gz` |

The full kit includes both apps, a 16 MiB sample with 13 known files, the guide, license notices and corresponding source. Extract the Mac desktop ZIP to keep `Rescue.app` together. Standalone Unix binaries may need `chmod +x`. The Windows desktop needs WebView2. On Linux use Ubuntu 24.04 or a compatible system with GTK 3, WebKitGTK 4.1 and Ayatana AppIndicator.

[Check SHA-256 and GitHub build provenance](https://github.com/xOscarCodes/rescue-rs/blob/v0.6.0/docs/downloads.md) before launch. The Windows binaries have no Authenticode signature. GitHub verifies the release workflow identity independently of any operating system publisher check.

### What changed

- Use **PhotoRec &amp; FAT recovery…** on the desktop to preview a script, saved session or FAT directory search before choosing a destination.
- Resume a [PhotoRec search](https://github.com/xOscarCodes/rescue-rs/blob/v0.6.0/docs/photorec-session.md) with `rescue scan disk.img --photorec-session saved/photorec.ses --sector-size 512`. Use the same disk and sector size. The session itself cannot confirm their identity.
- Preview and export contiguous file estimates from [surviving FAT directories](https://github.com/xOscarCodes/rescue-rs/blob/v0.6.0/docs/fat-unformat.md) after a quick format. Saved sessions restrict the search to the remaining ranges.
- Select **Reassemble fragmented files** or use `--fragments` for [progressive JPEG](https://github.com/xOscarCodes/rescue-rs/blob/v0.6.0/docs/progressive-jpeg.md) and [ZIP members](https://github.com/xOscarCodes/rescue-rs/blob/v0.6.0/docs/zip-members.md). Tests check the bytes and original sector locations.
- Run [classic TestDisk arguments](https://github.com/xOscarCodes/rescue-rs/blob/v0.6.0/docs/aliases.md) and try [temporary partition ranges or type hints](https://github.com/xOscarCodes/rescue-rs/blob/v0.6.0/docs/testdisk-selection.md) on a read-only source.
- [Rebuild partition tables](https://github.com/xOscarCodes/rescue-rs/blob/v0.6.0/docs/partition-recovery.md) using surviving boot records or ext superblocks. [Scripted repairs](https://github.com/xOscarCodes/rescue-rs/blob/v0.6.0/docs/testdisk-cmd.md) also support explicit MBR and GPT table writes, FAT and NTFS boot reconstruction and mirror repairs. Every repair requires a new output image.
- Replay a supported [external ext journal](https://github.com/xOscarCodes/rescue-rs/blob/v0.6.0/docs/extjournal.md) on a whole-image copy from the desktop, CLI or MCP. The journal must come from the same capture and belong to just one volume.
- [PhotoRec compatibility](https://github.com/xOscarCodes/rescue-rs/blob/v0.6.0/docs/carving-comparison.md) matched all 782 isolated registration probes in this comparison. Both tools wrote 181 files with matching bytes and suffixes and skipped 601. Review estimated results separately. The optional `paranoid_no` setting now supports block estimates for [134 families](https://github.com/xOscarCodes/rescue-rs/blob/v0.6.0/docs/photorec-more-blocks.md).

### Recovery limits

Preserve the original and recover to separate storage. [Coverage and differences](https://github.com/xOscarCodes/rescue-rs/blob/v0.6.0/docs/parity.md) include bounded fragment searches, incomplete script and format support, and no replay of shared journals or ext4 fast commits. Of 347 selectable format keys, 98 rely on estimated endings and 67 use estimates for some variants. A matching output digest cannot prove a recovered file was originally intact.
