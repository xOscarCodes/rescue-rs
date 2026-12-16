# Rescue

Rescue is an independent Rust port of selected [TestDisk and PhotoRec](https://github.com/cgsecurity/testdisk) workflows. Inspect a raw disk image, export partitions, look for deleted FAT files or carve files by content. The CLI and optional desktop app use the same recovery library.

**Work from a stable image.** Stop writing to the affected drive. Preserve the original and acquire a raw image with a separate imaging tool. Rescue opens a regular image file read-only. It needs random access and cannot take a device or pipe as input. Choose a private destination on a different drive with enough free space. Every output path passed with `-o` must be new.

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

## Coverage

| Workflow | Rescue supports | Limits |
| --- | --- | --- |
| TestDisk partition analysis | GPT, MBR and logical partitions, sector search, range export | Primary GPT reconstruction requires a valid backup and writes a full copy. No in-place repairs. |
| TestDisk undelete | FAT12/16/32 deleted short entries in the root directory | Assumes contiguous free clusters. No general filesystem browser or directory tree restoration. |
| PhotoRec carving | Parallel signature search, ordered format checks and streaming output | Assumes contiguous bytes. Original filenames and paths are generally unavailable. Extended signatures give estimated boundaries. |

Run `rescue formats` for the 21 structured families and `rescue formats --extended` for 197 additional families with estimated boundaries. Signature coverage differs from upstream parser coverage. This port does not invoke the C programs.

## Optional desktop

Install [Tauri 2 prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform, including GTK 3 and WebKitGTK 4.1 development packages on Linux, plus current Node.js LTS and npm. Build the separate app from the repository root.

```sh
(cd desktop && npm ci && npm run build)
cargo build --release --locked --manifest-path desktop/Cargo.toml
./desktop/target/release/rescue-desktop
```

Select the raw image and an existing output parent. The app creates a new child folder for recovery. Use **Verify folder** on that child folder. Partition export, GPT reconstruction and model training use the CLI.

## More

- [Recovery guide](docs/guide.md) covers ranges, limits, live JSON events, local classification and Rust integration.
- [Validation](docs/validation.md) describes tests and measurements. Run `cargo test --locked` for the root crate and `cargo test --locked --manifest-path desktop/Cargo.toml` after building the frontend for the desktop crate.
- [NOTICE](NOTICE) records the upstream revision and signature provenance. Licensed under [GPL-2.0-or-later](LICENSE).
