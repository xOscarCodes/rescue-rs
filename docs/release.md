Rescue 0.3.0 adds multi-run file recovery and copy-only journal replay to the Rust library, CLI and Tauri desktop app. Start with the included 16 MiB sample image and verify the 13 recovered files before trying your own image.

### Choose a download

| System | Download | Requirements |
| --- | --- | --- |
| Windows x86-64 | `windows-x86_64.zip` | Microsoft Edge WebView2 Runtime. The Windows build is unsigned. |
| macOS Intel and Apple silicon | `macos-universal-*.zip` | macOS 12 or later. See the signing status below. |
| Linux x86-64 | `linux-x86_64.tar.gz` | Ubuntu 24.04 or compatible, GTK 3, WebKitGTK 4.1 and Ayatana AppIndicator |

Each archive includes the desktop app, CLI, sample, guide, dependency notices and corresponding source. Use `SHA256SUMS` to verify the download. Extract the entire archive before launching.

### Recovery changes

- Search across gaps and reordered runs in supported PNG, Ogg, JPEG, gzip and ZIP files. Use the CLI’s `assemble` command for a known range map or for testing permutations of up to eight pieces.
- Replay supported internal ext3/ext4 and HFS+/HFSX journals into a **new raw image**. The original stays read-only.
- Recover ZIP64, streamed Matroska and WebM, free-format MP3 and NES 2.0 variants. Additional structural readers measure selected archives, databases, camera images, virtual disks, documents, game saves and Python bytecode. Of 346 selectable keys, 181 use only boundary checks, 66 combine boundary checks and estimates, and 99 still rely on estimates.
- Native builds exercise the Rust suites, recovery and verification, then launch the Tauri app and query both format catalogs on all four hosts.

### Limits

Full TestDisk and PhotoRec parity remains open. Automatic fragment search is bounded. External journals, ext4 fast commits and some format variants are unsupported. Extended mode can recover estimated lengths. A matching output digest shows that saved bytes have not changed since recovery. It cannot prove the original was complete. Always preserve the original and recover to a different drive.
