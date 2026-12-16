# TestDisk directory and export comparison

Rescue and TestDisk matched **45 of 45 file listings and exports** on seven
freshly formatted images. Each file had the expected volume-relative name,
size and deletion flag. Both copies had the same SHA-256 as the original.
The 45 cases include 31 live files and 14 deletions. Several payloads repeat
across volumes to expose differences between filesystems.

The 0.5.0 run also checked the [TestDisk script interface](testdisk-cmd.md)
against `fs-list` and `fs-copy` on the same images. Recursive listings, tree
exports and deleted-only exports had to agree with those native commands.
The driver verifies each manifest and compares every saved file by digest.

| Volume | Size in MiB | Live files | Deleted files | Matching directories |
| --- | ---: | ---: | ---: | ---: |
| FAT12 | 2 | 4 | 2 | 1 |
| FAT16 | 32 | 4 | 2 | 1 |
| FAT32 | 64 | 4 | 2 | 1 |
| ext2 | 32 | 5 | 2 | 2 |
| ext3 | 32 | 5 | 2 | 2 |
| ext4 | 32 | 5 | 2 | 2 |
| NTFS | 32 | 4 | 2 | 1 |

The [per-path results](comparison/filesystems.csv) include a listing
difference. Only Rescue showed the NTFS metadata records
`/$Extend/$ObjId`, `/$Extend/$Quota` and `/$Extend/$Reparse`.
Neither program exported them. The ten matching directories comprise
`/DIR` on every volume and `/lost+found` on each ext volume.
The comparison excludes the root, `.` and `..`.

[Run metadata](comparison/filesystem-versions.json) records the executable
versions, binary hashes, image hashes and CSV hash. The reference was built
from the [revision in NOTICE](../NOTICE),
`1656893508ab347212b9694e3fef40e6c26c3be4`, with ext2fs and NTFS-3G enabled.
A separate run with Debian TestDisk 7.2 and Rescue 0.4.0 produced the same CSV.

## How the test works

The [driver](../tools/compare_filesystems.py) creates private temporary
fixtures under a new output directory. It accepts no input image or device.
It sets the finished images to mode 0400 and checks that the SHA-256
of each image stays unchanged after running each program.

- Each volume contains a short text file, an empty file, a long name with
  spaces and a nested 65,539-byte binary file. Each ext image also contains
  a file with a hole confirmed by `debugfs bmap`.
- After writing all files, the driver removes a 20-byte text file and an
  8,193-byte binary file. It uses `mdel` on FAT and `debugfs rm` on ext.
  The [test-only C helper](../tools/compare_filesystems.c) uses NTFS-3G
  to create the directory and remove the resident and nonresident files
  without a kernel mount. The Rescue build has no dependency on this helper.
- FAT deletion destroys the first character of a short name. The expected
  paths are `/_ONE.TXT` and `/_ELETED.BIN`. The CSV retains the original
  names separately. Other paths must match exactly, including case.
- TestDisk runs in an empty destination using
  `/log /cmd ../volume.img partition_none,advanced,list,recursive,fullpathname,filecopy`.
  Its log supplies the paths, sizes and `X` deletion markers. For NTFS the
  driver also runs `partition_none,advanced,undelete,allundelete` in a
  separate directory. That command lists deleted records as `./name`.
- Rescue runs `fs-list --json`, `fs-copy` and `verify`. The driver uses
  the manifest to associate encoded host paths with original volume paths.
  It independently hashes the contents saved by both programs.

These images have no subsequent data writes or deliberately reused clusters.
In particular, `debugfs rm` leaves metadata that a mounted ext3 or ext4
filesystem may clear on unlink. These results do not measure recovery after
TRIM, damaged metadata or partial overwrites. The test does not compare
timestamps, ownership, permissions, on-disk allocation or directory ordering.

## Reproduce on Linux

Use Python 3.11 or later, a C compiler, dosfstools, mtools, e2fsprogs,
ntfs-3g and ntfs-3g-dev. The packaged Debian TestDisk 7.2 works.
To rebuild the pinned TestDisk, follow the [reference build instructions](comparison.md#reproduce-on-linux)
with `libext2fs-dev` and `ntfs-3g-dev` installed before configuring.
Check that `testdisk /version` reports both libraries.

```sh
cargo build --locked --release
python3 tools/compare_filesystems.py fs-run --rescue target/release/rescue \
  --testdisk /path/to/testdisk/src/testdisk
diff -u docs/comparison/filesystems.csv fs-run/filesystems.csv
```

Omit `--testdisk` to use the executable on `PATH`. Formatting timestamps
and random volume IDs can change image hashes between runs. Compare the CSV
for reproducible file results. A blank cell means that value was absent
or inapplicable. Missing or mismatched files, unexpected paths or exports,
directory differences and incomplete runs cause a nonzero exit. The three
known NTFS system names are reported separately unless exported, which
also fails the comparison. The driver removes temporary fixtures on exit.
