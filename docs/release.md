Rescue 0.4.0 adds a local MCP server to the standalone CLI, a volume inspector to the Tauri desktop app and new tools for recovering directories and repairing copies of disk images.

### Choose a download

| System | Desktop only | CLI with MCP | Full kit |
| --- | --- | --- | --- |
| Windows x86-64 | `rescue-desktop-v0.4.0-windows-x86_64.exe` | `rescue-v0.4.0-windows-x86_64.exe` | `rescue-v0.4.0-windows-x86_64.zip` |
| macOS 12+, Intel and Apple silicon | `rescue-desktop-v0.4.0-macos-universal-….zip` | `rescue-v0.4.0-macos-universal-…` | `rescue-v0.4.0-macos-universal-….zip` |
| Linux x86-64 | `rescue-desktop-v0.4.0-linux-x86_64` | `rescue-v0.4.0-linux-x86_64` | `rescue-v0.4.0-linux-x86_64.tar.gz` |

The full kit includes both apps, a 16 MiB sample with 13 known files, the guide, license notices and corresponding source. Extract the Mac desktop ZIP to keep `Rescue.app` together. Standalone Unix binaries may need `chmod +x`. The Windows desktop needs WebView2. On Linux use Ubuntu 24.04 or a compatible system with GTK 3, WebKitGTK 4.1 and Ayatana AppIndicator.

[Check SHA-256 and GitHub build provenance](https://github.com/xOscarCodes/rescue-rs/blob/v0.4.0/docs/downloads.md) before launch. The Windows binaries have no Authenticode signature. GitHub verifies the release workflow identity independently of any operating system publisher check.

### What's new

- [Connect a local MCP client](https://github.com/xOscarCodes/rescue-rs/blob/v0.4.0/docs/mcp.md) to inspect images, run recovery jobs, follow progress, cancel work and verify results. Access defaults to read-only. Saving files requires an explicit write grant and a separate destination root.
- Browse and export directory trees with SHA-256 manifests, inspect ReiserFS, search for orphan FAT directories after a quick format and select ext block groups. Review volume evidence in the desktop app before saving a repaired copy.
- Load TestDisk partition logs, locate lost volumes via backup structures, build explicit MBR or GPT layouts, compare NTFS mirror records and reconstruct supported boot sectors on new copies.
- Continue interrupted scans in a fresh directory, export uncarved bytes, identify files recursively, organize copies from metadata and produce DFXML reports.
- Recognize additional ZIP subtypes and TGA images, reject false positives and validate more file endings. In a [controlled comparison](https://github.com/xOscarCodes/rescue-rs/blob/v0.4.0/docs/comparison.md), extended scanning reproduced 52 of 53 originals byte for byte. The TAR member survived without optional archive padding.

### Before using real media

Preserve the original and recover to a separate drive. [Workflow coverage](https://github.com/xOscarCodes/rescue-rs/blob/v0.4.0/docs/parity.md) is incomplete. Automatic fragment search is bounded. External journals, ext4 fast commits and some format variants remain unsupported. Of 347 selectable keys, 98 rely on estimated endings and 67 use estimates for some variants. A matching digest cannot establish that a file was complete before it was saved. A [paired benchmark](https://github.com/xOscarCodes/rescue-rs/blob/v0.4.0/docs/benchmark.md) measured lower throughput than 0.3.0 on a shared VM.
