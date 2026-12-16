# Rescue

[![Native builds and tests](https://github.com/xOscarCodes/rescue-rs/actions/workflows/native.yml/badge.svg)](https://github.com/xOscarCodes/rescue-rs/actions/workflows/native.yml) · [Download releases](https://github.com/xOscarCodes/rescue-rs/releases) · [Format coverage](docs/formats.md) · [Recovery guide](docs/guide.md) · [MCP setup](docs/mcp.md) · [Upstream comparison](docs/parity.md)

Rescue is an independent Rust port of selected [TestDisk and PhotoRec](https://github.com/cgsecurity/testdisk) workflows. Inspect a raw disk image or E01, Ex01 or S01 evidence set, recover named files from filesystem records or find files by their contents when names and directories are gone. The standalone CLI, Tauri 2 desktop app and local MCP server use the same recovery library.

**Work from a stable image.** Stop writing to the affected drive. Preserve the original. Use [disk discovery and acquisition](docs/acquire.md) on Linux, Windows or macOS to identify an offline disk and copy it to a separate device. The `acquire` command also copies regular files and supported Unix block devices. Analysis and recovery open seekable image files read-only. Choose a private destination on a different drive with enough free space. Use new output paths. Only `acquire --resume` continues writing into an earlier acquisition. [Continue an interrupted carve](docs/resume.md) with `recover --continue-from` and a fresh destination.

![Rescue desktop at 100% after recovering 13 sample files, with size and integrity details](docs/desktop.png)

*The sample scan recovered 13 files from a 16 MiB image. Select **Verify files** to check the saved bytes against the manifest.*

## Downloads

[Get the latest release](https://github.com/xOscarCodes/rescue-rs/releases/latest) and choose the file for your system. The CLI includes the MCP server. The desktop application runs independently.

| System | Desktop | CLI | Full kit |
| --- | --- | --- | --- |
| Windows x86-64 | `rescue-desktop-…-windows-x86_64.exe` | `rescue-…-windows-x86_64.exe` | `windows-x86_64.zip` |
| macOS 12+, Apple silicon and Intel | `rescue-desktop-…-macos-universal-….zip` | `rescue-…-macos-universal-…` | `rescue-…-macos-universal-….zip` |
| Linux x86-64 | `rescue-desktop-…-linux-x86_64` | `rescue-…-linux-x86_64` | `linux-x86_64.tar.gz` |

The full kit includes both programs, a sample, license notices, guides and source. On macOS extract the desktop archive to keep `Rescue.app` together. Standalone Unix binaries may need `chmod +x` after downloading. Check the [verification and platform requirements](docs/downloads.md) before launching.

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
| Choose a whole disk to image | `devices` then [`acquire-disk`](docs/acquire.md) | Check the disk identity and destination drive before reading. MCP requires an explicit disk grant. |
| Reuse a command script | [TestDisk analysis, export and repairs](docs/testdisk-cmd.md) or [PhotoRec selections](docs/photorec-cmd.md) | Check the original [table slot](docs/architecture.md). Unsupported commands fail before recovery starts. |
| Find a [missing volume](docs/legacy.md) | `inspect --deep`, then `export` for an exact byte range | Review overlapping candidates. A signature can survive after a volume is lost. |
| Recover after a quick FAT format | [Preview orphaned directories and export estimates](docs/fat-unformat.md) with `unformat-list` or `search,status=unformat` | Requires surviving directory records. Estimates assume contiguous data. |
| Browse a volume with a damaged primary | [Read from a backup](docs/fs-backup.md) with `fs-list --use-backup` | Supply the exact FAT32, exFAT or NTFS volume bounds and sector size. |
| Copy an entire folder | [`fs-copy`](docs/fs-copy.md), then `verify` | Review encoded host names and per-file SHA-256 records. [ReiserFS 3.x](docs/reiser.md) supports live records. |
| Copy a named or deleted file | `fs-list` and `fs-recover` on [FAT12/16/32 or exFAT](docs/fatvol.md), [NTFS](docs/ntfs.md), [ext2/3/4](docs/ext.md) or [HFS+/HFSX](docs/hfs.md) | Use the same image, volume offset and record ID. Free clusters may have been reused. HFS readers list existing files only. |
| Recover by file type | `scan` and `recover`, optionally with `--unallocated` on those filesystems | Carving usually loses names and paths. Free-space scans require readable allocation metadata. |
| Recover a split file | [Fragment search](docs/fragments.md) with `--fragments` | Searches up to 128 runs, including pieces before the header and out-of-order data. [Gap tests](docs/fragment-comparison.md) and [sector orders](docs/permutations.md) cover JPEG, PNG, gzip, ZIP and Ogg. |
| Join known ranges | [`assemble`](docs/guide.md#assemble-known-ranges) with a JSON map | Supply a digest, a format check or an explicit `--raw` export. `--reorder` tests every order of up to eight pieces. |
| Recover pending metadata | `replay-journal` for [ext3/ext4](docs/extjournal.md) or [HFS+/HFSX](docs/hfsjournal.md) | Write a new raw copy. For a supported external ext journal, add `--external-journal journal.img`. Inspect the copy unmounted. |
| Reconstruct a partition table | `repair-gpt` from the surviving valid GPT or [`rebuild`](docs/mbr.md) from volume starts and optional backup records | Both write a full image copy. Review the new table before relying on it. |
| Rebuild a damaged filesystem on a copy | [FAT mirrors](docs/fat-rebuild.md), [NTFS MFT](docs/mft.md), [NTFS boot](docs/ntfs-rebuild.md), [HFS headers](docs/hfs-repair.md) | The engine refuses ambiguous donors. See the [workflow comparison](docs/parity.md) for scope. |
| Inspect and document results | [`fidentify` and `identify-tree`](docs/identify.md), [`organize`](docs/organize.md) and [`dfxml`](docs/dfxml.md) | Embedded metadata is advisory. DFXML reports byte runs and SHA-256. |
| Restore a [volume boot record](docs/boot.md) | `repair-boot` for FAT32, exFAT or NTFS | One intact record and the exact volume bounds are required. |

For [classic command arguments](docs/aliases.md), try `rescue -lu disk.img`. To import a [saved PhotoRec session](docs/photorec-session.md), supply the original image and sector size. Run `rescue scan disk.img --photorec-session saved/photorec.ses --sector-size 512` to preview the remaining ranges.

Use [`--photorec-compat`](docs/photorec-fallback.md) to include some incomplete files that PhotoRec saves. Review `.estimated` outputs separately. They can include unrelated data.

Run `rescue formats` for 178 default keys and `rescue formats --extended` for all 347. Extended search includes 67 keys with mixed coverage and 98 that rely on estimated endings. See the [format inventory](docs/formats.md) for coverage and the [guide](docs/guide.md) for examples. A registered signature does not imply support for every variant or all upstream checks. Rescue implements a subset of TestDisk and PhotoRec in Rust. It does not invoke either C program or repair the source in place.

## What the comparisons cover

- [Progressive JPEG recovery](docs/progressive-jpeg.md) matched the original bytes for 96 sector arrangements across two encodings. Both overwritten controls were rejected.
- [63 live and deleted files](docs/filesystem-comparison.md) on FAT12, FAT16, FAT32, exFAT, ext2, ext3, ext4 and NTFS matched their originals.
- [21 repaired or rebuilt partition tables](docs/partition-recovery.md) exposed all 38 expected ranges to both Rescue and TestDisk. The checks included lost primary boot sectors and ext superblocks.
- [52 of 53 complete files](docs/comparison.md) matched byte for byte with `--extended`. Specifying the TAR writer’s known record size with `--extended --tar-blocking-factor 20` preserved the optional padding for **53 of 53** exact matches.
- [Multi-member ZIP recovery](docs/zip-members.md) matched all ten fragmented fixtures. In a separate stress test 146 of 156 matched both bytes and original source locations. Ten were omitted.
- [790 checked identification probes](docs/comparison.md#checked-fidentify-labels) matched the upstream label or unknown result with and without a family filter. The [plain and checked tests](docs/identify-raw.md) also matched the labels on all 53 complete samples and their 512-byte and 1,024-byte prefixes. A header label can lack a measurable file end.
- [782 isolated carving probes](docs/carving-comparison.md) produced the same results with `--photorec-compat` and PhotoRec. Both saved 181 files with matching bytes and suffixes and skipped 601. Extended mode alone skipped 19 of the 181. [24 nonempty fixtures](docs/variant-checks.md) test the affected families and both QuarkXPress headers.

These generated images test specific inputs. Results from damaged media depend on the surviving metadata and file contents.

## Connect an AI client

Configure a local MCP client to launch the CLI over standard input and output. Start with a dedicated read-only input folder.

```sh
rescue mcp --source-root /mnt/evidence/case-17
```

See [MCP configuration](docs/mcp.md) for JSON and TOML examples, background jobs and write permissions. Recovery tools appear only when you supply a separate output folder and explicitly enable writes. Your client may send tool results to its model provider. Keep sensitive evidence within an approved environment.

## Optional desktop

Install [Tauri 2 prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform, including GTK 3 and WebKitGTK 4.1 development packages on Linux, plus current Node.js LTS and npm. Build the separate app from the repository root.

```sh
(cd desktop && npm ci && npm run build)
cargo build --release --locked --manifest-path desktop/Cargo.toml
./desktop/target/release/rescue-desktop
```

Choose an image and use **Inspect partitions** to select a volume. Open **Browse files** for individual records. For carving, select an existing destination parent and start recovery. Verify the new child folder when finished. See the [desktop guide](desktop/README.md) for filters and settings.

<details>
<summary>Preview a saved PhotoRec session, script or FAT recovery</summary>

Open **PhotoRec &amp; FAT recovery…** below Scan settings. Choose the method and confirm the original sector size. **Preview scan** reports the number of candidates before you select an output folder. For a repeatable example on the sample, use `partition_none,fileopt,everything,disable,jpg,enable,png,enable,search`.

![Tauri preview of a PhotoRec script reporting three JPEG or PNG candidates and no files saved](docs/photorec-preview.png)

</details>

<details>
<summary>Choose between standard, extended and PhotoRec matching</summary>

Open **Scan settings → File types**. Standard searches 178 file types. Extended and PhotoRec compatibility offer 347. PhotoRec compatibility accepts some additional incomplete headers. Check estimated outputs for unrelated data.

![Rescue file type settings with PhotoRec compatibility selected and 347 file types available](docs/compatibility.png)

</details>

![Volume tools showing the primary and four backup superblocks in an ext4 partition](docs/volumes.png)

*Volume tools can inspect surviving metadata and save supported repairs to a new raw image.*

![Filesystem browser showing a live file and a deleted file inside a FAT directory](docs/browser.png)

*Filter by deleted or recoverable entries, then use **Save as…** to export one record to a new file.*

<details>
<summary>See folder export and partial NTFS recovery</summary>

![Copy folder dialog showing a deleted-only filter, maximum file count and a size limit](docs/copy-tree.png)

Use **Copy folder…** to include all subfolders. After export, run **Verify files** on the new directory to [check the saved bytes](docs/copy-verified.png).

![Partial NTFS export prompt showing how many bytes Rescue would replace with zeros](docs/partial-ntfs.png)

Individual [NTFS exports](docs/ntfs.md) can preserve the surviving bytes when some clusters have been reused. Review the estimated loss before approving a partial export. Batch exports keep the strict checks.

</details>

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
