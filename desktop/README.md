# Rescue desktop

This optional Tauri 2 app uses the local Rust library without its CLI features. Install current stable Rust, Node.js 22 or newer with npm, and the [Tauri desktop prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform. Linux needs GTK 3 and WebKitGTK 4.1 development files.

Run from this directory. The UI build checks TypeScript and bundles assets locally. Cargo embeds them into the executable. Rebuild the UI before recompiling changes under `ui/` or `icons/`.

```sh
npm ci
npm run build
cargo test --locked
cargo build --release --locked
./target/release/rescue-desktop
```

Use `rescue-desktop.exe` on Windows. A custom `CARGO_TARGET_DIR` changes the output location. These commands produce an executable without packaging an installer. For a debug run use `cargo run --locked` after the UI build.

## Recover files

1. Pick a raw image. **Inspect partitions** reads the partition table at the chosen sector size. Select a partition from the resulting range menu or keep the whole image. The desktop does a quick inspection. Deep searches and partition export are available through the CLI.
2. Select a trusted parent directory on a separate drive. Each recovery creates a new child folder named `Rescue-<Unix milliseconds>`. Keep the source image unchanged during inspection and recovery.
3. Adjust **Scan settings** if necessary. Estimated or partial files can contain unrelated data. A local model trained with Rescue can label files without uploading them. Its labels do not determine integrity.
4. Start recovery. The table shows the latest 100 files. Hover over a filename for its SHA-256. The full list is in `manifest.jsonl`. Cancellation preserves committed files and records an incomplete run. Closing the window during recovery requests cancellation. Close again after the worker stops.
5. Use **Verify files** for the last output, or **Verify folder** to select another run. Verification checks the saved bytes against the local manifest. It cannot prove authenticity or that the original file was intact. Handle recovered files as untrusted data.

Only native picker selections supply file paths. The app uses no shell, external scripts or general filesystem permission in the webview. Verification can take time and runs to completion.
