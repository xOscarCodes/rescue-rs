# Rescue

[![Native builds and tests](https://github.com/xOscarCodes/rescue-rs/actions/workflows/native.yml/badge.svg)](https://github.com/xOscarCodes/rescue-rs/actions/workflows/native.yml) · [Download releases](https://github.com/xOscarCodes/rescue-rs/releases) · [Format coverage](docs/formats.md) · [Recovery guide](docs/guide.md)

Rescue is an independent Rust port of selected [TestDisk and PhotoRec](https://github.com/cgsecurity/testdisk) workflows. Inspect a raw disk image or E01, Ex01 or S01 evidence set, recover named files from filesystem records or find files by their contents when names and directories are gone. The CLI and optional desktop app use the same recovery library.

**Work from a stable image.** Stop writing to the affected drive. Preserve the original. The [acquire command](docs/acquire.md) copies regular files and supported Unix block devices. Analysis and recovery open seekable image files read-only. Choose a private destination on a different drive with enough free space. Use new output paths. Only `acquire --resume` continues a compatible incomplete copy.

![Rescue desktop at 100% after recovering 13 sample files, with size and integrity details](docs/desktop.png)

*The sample scan recovered 13 files from a 16 MiB image. Select **Verify files** to check the saved bytes against the manifest.*

## Try the sample

[Download the kit for your system](https://github.com/xOscarCodes/rescue-rs/releases/latest) and extract the entire archive. Start `rescue-desktop` on Linux, `rescue-desktop.exe` on Windows or `Rescue.app` on macOS. Open `Sample/image.dd` and choose an empty destination. The kit includes expected hashes for comparison. If you prefer the CLI, run `./rescue scan Sample/image.dd` from the extracted directory, or `.\rescue.exe scan Sample/image.dd` in PowerShell.

## First recovery

From the repository root, use current stable Rust with Cargo and a native linker. The CLI needs no Node.js or desktop libraries. These shell examples assume the image is `disk.img` and a separate output drive is mounted at `/mnt/recovery`.

```sh
cargo build --release --locked
export PATH="$PWD/target/release:$PATH"
rescue inspect disk.img
rescue scan disk.img --formats jpg,png
```

The scan reports candidates without saving files. Check the estimated space needed, then run the same selection with a new directory name.

```sh
rescue recover disk.img --formats jpg,png -o /mnt/recovery/photos
rescue verify /mnt/recovery/photos
```

Keep the recovered files together with `manifest.jsonl` and `summary.json`. Verification checks saved bytes against the recorded SHA-256 digests and checks run completeness. A matching digest cannot prove a file was intact before recovery. Treat recovered content as untrusted.

## Choose a workflow

| Goal | Start here | What to check |
| --- | --- | --- |
| Find a [missing volume](docs/legacy.md) | `inspect --deep`, then `export` for an exact byte range | Review overlapping candidates. A signature can survive after a volume is lost. |
| Copy a named or deleted file | `fs-list` and `fs-recover` on [FAT12/16/32 or exFAT](docs/fatvol.md), [NTFS](docs/ntfs.md), [ext2/3/4](docs/ext.md) or [HFS+/HFSX](docs/hfs.md) | Use the same image, volume offset and record ID. Free clusters may have been reused. HFS readers list existing files only. |
| Recover by file type | `scan` and `recover`, optionally with `--unallocated` on those filesystems | Carving usually loses names and paths. Free-space scans require readable allocation metadata. |
| Recover a split file | [Fragment search](docs/fragments.md) with `--fragments` | Searches multiple runs, including reordered pieces, for selected JPEG, PNG, gzip, ZIP and Ogg variants. |
| Join known ranges | [`assemble`](docs/guide.md#assemble-known-ranges) with a JSON map | Supply a digest, a format check or an explicit `--raw` export. `--reorder` tests every order of up to eight pieces. |
| Recover pending metadata | `replay-journal` for [ext3/ext4](docs/extjournal.md) or [HFS+/HFSX](docs/hfsjournal.md) | Replay supported internal journals on a new raw copy. Inspect that copy separately. |
| Reconstruct a partition table | `repair-gpt` from the surviving valid GPT or `rebuild` from selected volume starts | Both write a full image copy. Review the new table before relying on it. |
| Restore a [volume boot record](docs/boot.md) | `repair-boot` for FAT32, exFAT or NTFS | One intact record and the exact volume bounds are required. |

Run `rescue formats` for 178 default keys and `rescue formats --extended` for all 346. Extended search includes 57 keys with mixed coverage and 108 that rely on estimated endings. See the [format inventory](docs/formats.md) for coverage and the [guide](docs/guide.md) for examples. A registered signature does not imply support for every variant or all upstream checks. Rescue implements a subset of TestDisk and PhotoRec in Rust. It does not invoke either C program or repair the source in place.

## Optional desktop

Install [Tauri 2 prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform, including GTK 3 and WebKitGTK 4.1 development packages on Linux, plus current Node.js LTS and npm. Build the separate app from the repository root.

```sh
(cd desktop && npm ci && npm run build)
cargo build --release --locked --manifest-path desktop/Cargo.toml
./desktop/target/release/rescue-desktop
```

Choose an image and use **Inspect partitions** to select a volume. Open **Browse files** for individual records. For carving, select an existing destination parent and start recovery. Verify the new child folder when finished. See the [desktop guide](desktop/README.md) for filters and settings.

![Filesystem browser showing a live file and a deleted file inside a FAT directory](docs/browser.png)

*Filter by deleted or recoverable entries, then use **Save as…** to export one record to a new file.*

<details>
<summary>See journal replay on an ext4 image</summary>

![Replay result showing one committed transaction and one incomplete transaction skipped on a new raw copy](docs/journal.png)

The original stays selected. Open the new copy separately to inspect it.

</details>

## Builds and checks

Both the CLI and desktop are standalone build targets. The Rust library can also be used with CLI features disabled. The executable builds assume the platform runtime dependencies are installed. They do not create installers.

| Target | Validation scope |
| --- | --- |
| Linux x86-64 | Native Rust tests, release CLI and desktop launch |
| Windows x86-64 | Native Windows build, Rust tests and release CLI and desktop launch |
| macOS Apple silicon and Intel | Native builds, Rust tests and release CLI and desktop launch on both architectures |

Run the root tests from the repository root. The last command requires the desktop frontend build above.

```sh
cargo test --locked --all-targets
cargo test --locked --no-default-features
cargo test --locked --manifest-path desktop/Cargo.toml
```

The [native CI workflow](.github/workflows/native.yml) runs Rust tests, frontend checks, the desktop build and a CLI recovery on Windows, Intel and Apple silicon macOS, and Linux. A webview check opens the bundled app and loads both catalogs. The [release workflow](.github/workflows/release.yml) packages only the binaries from a passing build of the tagged commit.

The fixtures cover filesystem records and allocation maps, disk tables, parser boundaries, fragment joins, output collisions, cancellation and verification. They cannot predict success on a damaged drive. See [validation notes](docs/validation.md) for measurement context and [NOTICE](NOTICE) for upstream attribution. Licensed under [GPL-2.0-or-later](LICENSE).
