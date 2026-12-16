# HFS+ and HFSX

Use a stable raw image or supported EWF evidence set and the absolute byte offset of the volume. The primary volume header must be readable at that offset plus 1024 bytes. For an HFS wrapper or hybrid image, specify the start of the embedded HFS+ volume. Classic HFS and APFS have different layouts.

## Browsing and export

`hfs::list` walks the linked catalog leaves twice. The first pass indexes folders by catalog node ID (CNID) and checks for duplicate IDs. The second pass resolves parent chains and reports live files and folders below the root. The reader preserves catalog order and decodes the UTF-16BE names for display, replacing malformed characters, path separators and unsafe controls. Display paths can collide.

Use the numeric ID returned on the same image and offset with `hfs::recover`. Choose a fresh destination yourself. Data forks use the file CNID. A nonempty resource fork appears as a second row with the suffix `/..namedfork/rsrc` and ID `CNID + 4294967296`. Export each fork to its own file. The returned SHA-256 describes the exact bytes exported. The reader does not copy Finder metadata, extended attributes or permissions.

For example, a file with CNID 17 has data ID 17 and resource ID 4294967313. The reader supports empty data forks, discontiguous allocation runs and continuation records from the extents overflow B-tree. It checks the advertised logical and allocated sizes, extent coverage, overlaps within a fork, allocation bits and known reserved areas. If the two mapped forks of a file overlap, both are unavailable. Malformed individual forks are marked unrecoverable. A structural error in the metadata can stop the entire operation. Discard any partial listing after an error.

## Free space

`hfs::free_ranges` reads the allocation file through its extent map. It verifies that known special files and volume header areas are allocated and checks the free count against the volume header before reporting runs. Each callback receives an absolute offset and byte length in ascending order. Padding bits and unused bitmap bytes are ignored. Free space can contain remnants of deleted files. The catalog reader does not reconstruct deleted records from slack.

## Limits

- Browsing never applies pending journal transactions automatically. Use [journal replay](hfsjournal.md) to produce a separate raw image first.
- No alternate header fallback, decompression, hard-link resolution or symlink traversal. Special files, indirect hard-link records, symlinks and files marked `UF_COMPRESSED` are unavailable for export. An unclean volume can expose stale metadata.
- The extents overflow file must fit in its own eight inline extents. Other forks can use up to 262,144 extents each. The overflow index accepts up to 262,144 records. A B-tree traversal accepts up to four million records and 2 GiB of leaf data. Allocation checks have a 16 GiB budget charged by bitmap page, including cache hits.
- Browsing accepts up to two million catalog entries and 500,000 folders, 32 MiB of folder names, 512 path components, 4096 bytes per base path and 128 MiB of emitted path text.
- These checks cannot establish content integrity or detect every form of corruption. The reader follows leaf links without checking every index node or proving that unrelated files have distinct allocation runs. A successful export can still contain damaged bytes.

The on-disk structures follow [Apple Technical Note TN1150](https://developer.apple.com/library/archive/technotes/tn/tn1150.html). Run the generated-image tests with `cargo test --no-default-features --lib hfs::` on any supported platform.
