Rescue 0.5.0 can image a selected disk, run common TestDisk and PhotoRec scripts, recover more fragmented files and export folders from the desktop app. Each CLI download includes the local MCP server.

### Choose a download

| System | Desktop only | CLI with MCP | Full kit |
| --- | --- | --- | --- |
| Windows x86-64 | `rescue-desktop-v0.5.0-windows-x86_64.exe` | `rescue-v0.5.0-windows-x86_64.exe` | `rescue-v0.5.0-windows-x86_64.zip` |
| macOS 12+, Intel and Apple silicon | `rescue-desktop-v0.5.0-macos-universal-….zip` | `rescue-v0.5.0-macos-universal-…` | `rescue-v0.5.0-macos-universal-….zip` |
| Linux x86-64 | `rescue-desktop-v0.5.0-linux-x86_64` | `rescue-v0.5.0-linux-x86_64` | `rescue-v0.5.0-linux-x86_64.tar.gz` |

The full kit includes both apps, a 16 MiB sample with 13 known files, the guide, license notices and corresponding source. Extract the Mac desktop ZIP to keep `Rescue.app` together. Standalone Unix binaries may need `chmod +x`. The Windows desktop needs WebView2. On Linux use Ubuntu 24.04 or a compatible system with GTK 3, WebKitGTK 4.1 and Ayatana AppIndicator.

[Check SHA-256 and GitHub build provenance](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.0/docs/downloads.md) before launch. The Windows binaries have no Authenticode signature. GitHub verifies the release workflow identity independently of any operating system publisher check.

### What's new

- Inspect OS disk metadata with `rescue devices`. [Acquire an explicitly selected disk](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.0/docs/acquire.md) to separate storage. The [MCP server](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.0/docs/mcp.md) requires a grant for each device, plus a separate output folder and explicit permission for writes.
- Run [TestDisk analysis, backup and directory export](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.0/docs/testdisk-cmd.md) or [PhotoRec search scripts](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.0/docs/photorec-cmd.md). Select partition slots, alignment, file families or ext groups. Inspect boot records, find alternate superblocks or export a whole partition. Supported files can be reassembled across ext2 indirect blocks. Both the CLI and MCP validate the script before starting recovery.
- Use the desktop app to copy a folder or volume, verify the result and browse a volume from a valid backup boot record. Individual [NTFS exports](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.0/docs/ntfs.md) can explicitly replace reused clusters with zeros. Batch recovery remains strict.
- Recover pieces stored before a file header or in shuffled order. The [fragment comparison](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.0/docs/fragment-comparison.md) reproduced 25 of 25 fragmented originals exactly with `--fragments`. Five overwritten controls produced no files with this option.
- Use [`fidentify`](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.0/docs/identify.md) from the CLI or MCP to check files and directory trees with upstream selectors. Read additional embedded names and dates. The [checked labels](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.0/docs/comparison.md#checked-fidentify-labels) matched both sets of 790 sparse probes, including unknowns. A label cannot establish that a file is complete.
- Recover [additional format variants](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.0/docs/variant-checks.md) including tiled OpenEXR, grouped Ogg, streamed FLAC and older archive and packet capture layouts. Load [custom signature rules](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.0/docs/custom-signatures.md) from an explicit file.

### Evidence and limits

In [filesystem comparisons](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.0/docs/filesystem-comparison.md), both tools reproduced all 45 live and deleted files. An [extended scan](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.0/docs/comparison.md) matched 52 of 53 originals byte for byte. TAR lost optional padding. These tests use generated images. They do not measure recovery rates on failing drives. [Repeated benchmarks](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.0/docs/benchmark.md) showed higher median throughput on noise and a lower four-worker median on sparse images than 0.4.0 on the same shared host.

Preserve the original and recover to a separate drive. [Workflow coverage](https://github.com/xOscarCodes/rescue-rs/blob/v0.5.0/docs/parity.md) is incomplete. Automatic fragment search is bounded. External journals, ext4 fast commits, some script commands and specialized format variants remain unsupported. Of 347 selectable keys, 98 rely on estimated endings and 67 use estimates for some variants. A matching output digest cannot establish that a recovered file was originally intact.
