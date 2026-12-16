# Rescue desktop

This optional Tauri 2 app uses the local Rust library without its CLI features. Install current stable Rust, Node.js 22 or newer with npm, and the [Tauri desktop prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform. Linux needs GTK 3 and WebKitGTK 4.1 development files.

Run from this directory. The UI build checks TypeScript and bundles assets locally. Cargo embeds them into the executable. Rebuild the UI before recompiling changes under `ui/` or `icons/`.

```sh
npm ci
npm test
npm run build
cargo test --locked
cargo build --release --locked
./target/release/rescue-desktop
```

Use `rescue-desktop.exe` on Windows. A custom `CARGO_TARGET_DIR` changes the output location. These commands produce an executable without packaging an installer. For a debug run use `cargo run --locked` after the UI build.

## Choose a method

For a known name or path, [browse the volume](#browse-an-existing-filesystem) first. A surviving record can describe several fragments. If that fails, scan for file types using the steps below. For a saved search, a PhotoRec command or a quick-formatted FAT volume, open [PhotoRec & FAT recovery](#photorec--fat-recovery). The [CLI guide](../docs/guide.md) covers dry scans, deep inspection, image export, partition reconstruction on a new copy, custom signatures and model training.

## Recover files by type

1. Pick a raw image or the first segment of an E01, Ex01 or S01 set. **Inspect partitions** reads the partition table at the chosen sector size. Select a partition from the resulting range menu or keep the whole image. Use **Deep search** to check sector boundaries for lost volumes. Review overlaps before selecting one. Use [Volume tools](#check-and-repair-volume-metadata) to inspect and repair volume metadata on a copy. The CLI also supports partition export, acquisition and partition table reconstruction.
2. Select a trusted parent directory on a separate drive. Each recovery creates a new child folder named `Rescue-<Unix milliseconds>`. Keep the source image unchanged during inspection and recovery.
3. Adjust **Scan settings** if necessary. Estimated or partial files can contain unrelated data. A local model trained with Rescue can label files without uploading them. Its labels do not determine integrity.
4. Start recovery. The table shows the latest 100 files. Hover over a filename for its SHA-256. The full list is in `manifest.jsonl`. Cancellation preserves committed files and records an incomplete run. Closing the window during recovery requests cancellation. Close again after the worker stops.
5. Use **Verify files** for the last output, or **Verify folder** to select another run. Verification checks the saved bytes against the local manifest. It cannot prove authenticity or that the original file was intact. Handle recovered files as untrusted data.

Only native picker selections supply file paths. The app uses no shell, external scripts or general filesystem permission in the webview. Use **Cancel verification** to stop a long check.

## PhotoRec & FAT recovery

Choose an image, then open **PhotoRec & FAT recovery…** below Scan settings. The dialog has its own recovery method, logical sector size and limits. The ordinary scan’s file filters, model and other settings stay separate. Choosing another image clears the session and resets the dialog.

| Method | How to select the search |
| --- | --- |
| **Saved PhotoRec session** | Keep **Whole image** selected. Pick the original `photorec.ses` separately. Rescue ignores the saved device name and applies the saved partition, pass, file types and remaining sector ranges after the cursor. The save cannot identify the disk or its sector size. Confirm both independently. |
| **PhotoRec script** | Keep **Whole image** selected. Paste the comma-separated search command alone. Review the syntax summary. Preview or recovery resolves the partition on the image. |
| **Quick-formatted FAT volume** | Choose an exact FAT12, FAT16 or FAT32 partition after inspection, or open a standalone volume. Leave **Require a readable FAT allocation map** checked unless the boot record was lost. Rescue excludes allocated and disputed clusters whenever a current FAT survives. |

For example, this [PhotoRec command](../docs/photorec-cmd.md) selects JPEG and PNG families on a standalone image.

```text
partition_none,fileopt,everything,disable,jpg,enable,png,enable,search
```

Use `partition_gpt,3` in place of `partition_none` for GPT slot 3. Omit `/cmd`, paths and shell quotes. Rescue parses the supported tokens locally. Use the CLI for custom signatures. **Allow weaker PhotoRec matches and suffixes** adds more estimates to signature scans. [Saved sessions](../docs/photorec-session.md) run one pass. Earlier PhotoRec output stays separate and duplicates are possible.

**Every [FAT directory result](../docs/fat-unformat.md) is an estimate.** This includes the `unformat` pass in a saved session. Rescue assumes contiguous clusters and saves every eligible record as an offset-based `.bin` file regardless of the saved signature filters. The bytes may belong to another file. A typed script using `status=unformat` must omit `fileopt`, `blocksize`, `options` and compatibility matching.

1. Check the source, sector size and limits. Leave **Max total (MiB)** blank for no total byte limit. An oversized FAT batch fails before saving any files.
2. **Preview scan** runs the full search read-only, even without a destination. Check the file count, bytes and skipped space. **Cancel preview** stops it. The last recovery report stays available.
3. To save, select a separate drive under **Destination** in the main window. Reopen the dialog if necessary. Keep the image and any session file unchanged. **Start recovery** inside the dialog runs the search again and saves to a fresh folder. The main window’s **Start recovery** always runs an ordinary signature scan.
4. Use **Cancel recovery** or **Verify files** as for ordinary scans. Verification checks the saved bytes and manifest. It cannot establish the original boundaries or contents.

## Browse an existing filesystem

Choose an image containing one volume, or inspect a partitioned image and select the desired partition in the range menu. Choose **Browse files** to list FAT12/16/32, exFAT, NTFS, ext2/3/4, HFS+/HFSX or ReiserFS 3.5/3.6 records. Whole image starts at byte zero. Choose the destination when saving a record or copying a folder. See the reader notes for [FAT and exFAT](../docs/fatvol.md), [NTFS](../docs/ntfs.md), [ext](../docs/ext.md), [HFS](../docs/hfs.md) and [ReiserFS](../docs/reiser.md). HFS and ReiserFS list live records only. ReiserFS requires a clean unmount.

- Search for a case-insensitive substring of a path. **Deleted only** and **Recoverable only** can be combined. The browser lists up to 100 entries per page. Listings over the 32 MiB cache budget require a new metadata scan for each search or page.
- **Save as…** rechecks the file by its exact ID. Choose a fresh filename on a separate drive. The dialog suggests a neutral filename derived from the record ID. The picker never uses an image label as a suggested filename. Existing paths cannot be overwritten.
- Copy the displayed SHA-256 digest to keep a record of the exported bytes. Single-file exports have no scan manifest. Allocation checks cannot guarantee that deleted contents survived intact. Keep the image stable throughout browsing and extraction.

### Save a partial deleted NTFS file

1. Choose **Deleted only** and clear **Recoverable only**. For assessed NTFS streams, the percentage estimates how many mapped clusters may survive, including sparse holes. It is rounded down. Hover over the percentage to see the byte count affected by reuse. Even 100% cannot guarantee intact content.
2. Use **Save partial…** for a stream with 1–99% estimated availability. Review the exact number of bytes that will be lost. Choose **Save with zeros…** only if you accept an incomplete file. The exporter skips reused clusters and substitutes zeros, preserving the original length. Choose a new filename on separate storage.
3. Record the stream ID, loss count and SHA-256 shown after saving. The hash covers the saved file including replacement zeros. A stream with zero or unknown availability cannot be partially exported. See [NTFS recovery](../docs/ntfs.md) for details.

Partial recovery also works with a validated NTFS boot backup. It applies to one stream at a time. **Save as…**, **Recoverable only** and recursive copies still require the usual allocation checks.

### Copy a folder or volume

1. Choose **Copy folder…** on a directory row, or **Copy volume files…** for the entire filesystem. Clear **Recoverable only** to see directories. The folder includes all matching descendants of that exact, case-sensitive path. Records sharing the same display path are grouped together.
2. Review the scope. The copy spans all pages even when a search is active. **Copy deleted files only** starts with the current **Deleted only** setting and can be changed independently. The default maximum is 100,000 files. Leave the size limit blank for no total byte cap. Sparse holes count toward the limit. Files that cannot be recovered or do not fit are skipped.
3. Choose a trusted parent folder on a separate drive. Rescue creates a new `Rescue-files-<Unix milliseconds>` folder. The `files/` tree uses portable names. See `manifest.jsonl` for original labels, record IDs, output paths and SHA-256 hashes. **Cancel copy** keeps completed files. An interrupted copy has no successful `summary.json`.
4. Check the saved and skipped counts. **Verify copy** checks the saved tree, manifest and completion summary. To check it later, use **Verify folder…** and select the folder containing the manifest. A copy that reached its limits can verify successfully. Verification covers the saved files only.

### Browse with a boot backup

If the primary boot record is damaged on a FAT32, exFAT or NTFS volume, open **Browse files** and choose **Use boot backup…** even if the initial listing failed. Confirm the absolute byte offset, exact length and logical sector size. You can narrow the range inside your current selection. Exclude padding and include the final backup sector for NTFS.

**Browse with backup** requires a single validated backup and an invalid primary. The engine reads the backup in memory and revalidates it for both single-file and recursive recovery. No repaired image is created. Choose **Use primary** to return to normal browsing, or close and reopen the browser. See the [boot record guide](../docs/boot.md) for limitations.

## Check and repair volume metadata

Open a stable image and choose **Volume tools**. For a partitioned disk, use **Inspect partitions** first, select the volume from the range menu, then open the tools. The scan destination folder is independent of repairs.

![The desktop lists the primary ext4 superblock and four backups in a selected partition](../docs/volumes.png)

**Confirm the bounds independently.** The offset is measured from the start of the raw disk, even for a partition or EWF set. Enter exact decimal byte values. The range may be narrowed within the selection, for example to exclude partition padding. Use **Reset to selection** to restore the original values. For boot and FAT tools choose the volume’s logical sector size (512, 1024, 2048 or 4096 bytes). Include the final backup sector for NTFS. A wrong length or sector size can yield plausible reconstruction results.

| Operation | When to use it |
| --- | --- |
| [Check and repair the MFT](../docs/mft.md) | Compare the mirrored prefix of the NTFS file table. The check derives the sector size from surviving boot records. Review differing record numbers and validation errors. |
| [Rebuild both boot headers](../docs/ntfs-rebuild.md) | Both NTFS headers are lost. **Preview rebuild** scans the volume. Confirm the proposed offsets, cluster size and record sizes before saving. |
| [Compare and repair tables](../docs/fat-rebuild.md) | A valid FAT12/16/32 boot sector describes two mirrored tables. Compare them against the live directory tree. |
| [Find superblocks](../docs/ext-search.md) | Find ext2/3/4 primary and backup records without writing. The table gives volume-relative block numbers and absolute byte offsets, 100 rows per page. A surviving backup can be stale. |
| [Restore a boot record](../docs/boot.md) | A usable NTFS, FAT32 or exFAT boot record can restore its damaged counterpart. |
| [Rebuild a boot sector](../docs/fat-rebuild.md) | A FAT12/16/32 boot sector is lost and matching tables and live directory entries survive. |
| [Restore a volume header](../docs/hfs-repair.md) | One HFS, HFS+ or HFSX header survives. Exclude any outer HFS wrapper. Offset and length must be multiples of 512 bytes. |

Rescue offers **Save repaired copy…** after a successful NTFS reconstruction preview or an unambiguous MFT or FAT comparison. Use **Change settings** to clear the result and adjust the volume bounds or operation. The three operations under **Repair a copy** run their checks after you choose a new filename. The engine rejects conflicting evidence. **Cancel** requests a stop before publication.

Save to a separate drive with room for the **entire uncompressed disk**, including other partitions. Existing files cannot be replaced. The source stays selected. Open the new raw image to inspect or recover from it. A successful repair cannot establish that files are intact. Never boot from the copy.

## Replay a journal on a copy

After an unclean shutdown, replay can make committed changes visible, including deletions. Keep the original for comparison. Rescue reads [ext3 and ext4](../docs/extjournal.md) journals and internal [HFS+ and HFSX](../docs/hfsjournal.md) journals.

1. Choose a stable raw image or the first segment of a supported EWF set. For a partitioned disk, use **Inspect partitions** and select the volume in the range menu. Leave **Whole image** selected for a standalone volume.
2. Choose **Replay journal** and check the source and volume. For an internal journal, use **Save as…**. For a separate ext3 or ext4 log, select **Use an external ext3 or ext4 journal** and then **Choose journal…**. Pick the matching raw journal image first.
3. Choose a new filename on a separate drive with space for **the entire uncompressed disk**, including all other partitions. The scan destination folder is independent of this operation. Dismissing either picker discards the selections for this attempt. Use **Cancel replay** to request a stop before publication.
4. Review the output path, transaction and block counts. An incomplete ext transaction is skipped. HFS blocks without payload checksums can contain undetected damage. Replay does not verify filesystem consistency. The original stays selected. Open the new raw image in Rescue and select the same partition to browse or recover from the copy.

For an [external journal](../docs/extjournal.md#use-a-separate-journal-image), use the complete raw, single-user `journal_dev` volume from the **same snapshot** as the filesystem. Keep both images stable. Rescue opens both read-only. An older log can match the UUID and contain obsolete changes.

**Do not mount the copy, reattach the journal or replay the same log on the copy.** The copy retains the journal reference and the external log stays unchanged. Inspect the copy read-only in Rescue.

## Narrow a scan

In **Scan settings**, choose **File types** and select a matching mode. The app starts in **Standard**. Check the summary before starting each recovery, as the mode stays selected when you change images.

| Mode | What Rescue saves |
| --- | --- |
| **Standard** | Matches from the standard catalog. Estimated files are excluded. |
| **Extended** | Matches from the larger catalog, including files with estimated boundaries. |
| **PhotoRec compatibility** | Extended matches plus additional estimates from weaker signatures or incomplete headers. Rescue uses PhotoRec suffixes for some files. |

**Estimated files may be false matches or contain unrelated data.** Check the Integrity column. Turning off **Keep partial files** does not exclude estimates. Compatibility mode does not override a rejected fragment search.

Search by extension or description. Choose **Clear all** to clear the whole selection, then check the desired families. For example, choose ZIP for ZIP-based documents. In PhotoRec compatibility mode you can also search by output suffix, such as `.DS_Store` for the DSSTORE family or `.cp_` for CP. Switching modes keeps your selections and scans only families available in the chosen mode. See the [format inventory](../docs/formats.md) for coverage.

**Scan unallocated space only** uses the selected volume’s allocation metadata. Progress includes skipped areas. Average speed counts only scanned bytes. Files cannot span separate free runs. If the metadata is damaged, turn this option off and scan the entire selected range.

**Reassemble fragmented files** can join multiple runs for supported PNG, JPEG, gzip, ZIP and Ogg files. After the first run, fragments can be out of order or physically before the header within the same selected extent. Choose a block size from 512 B to 64 KiB. This can be much slower. The status panel reports joined files, ambiguous candidates and searches that hit work limits. Hover over a reassembled entry’s run count to see source offsets in copy order. The scan manifest contains exact byte offsets. Review [fragment search limits](../docs/fragments.md) before relying on a join.
