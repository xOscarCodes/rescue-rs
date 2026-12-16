# Partition recovery on damaged images

Rescue rebuilt or repaired **21 partition tables** on copies of synthetic images.
TestDisk and Rescue read all 38 expected data ranges from those copies.
The other three cases checked that Rescue refused a repair with conflicting or
nonstandard GPT metadata. All input image hashes stayed unchanged.

The [case results](comparison/partition-recovery.csv) cover 24 runs on 20 distinct
damaged images. Four images with a lost table and a lost filesystem primary
were each tested as both MBR and GPT. The [driver](../tools/compare_partition_recovery.py)
generated the filesystem locations independently of both programs. The tests
used 512-byte logical sectors and one known 8,193-byte file per volume.

## Search results

A match requires the exact starting byte and length. An incorrect start
counts as a missing expected range and an extra result. Each case contributes
its own ranges, including repeated inputs.

| Search | Exact ranges out of 42 | Missing | Extra | Cases with exactly the expected ranges |
| --- | ---: | ---: | ---: | ---: |
| TestDisk Quick Search | 35 | 7 | 3 | 17 |
| TestDisk Deeper Search | 39 | 3 | 4 | 19 |
| Rescue `inspect --deep` | 42 | 0 | 0 | 24 |

The TestDisk columns include every candidate in each Linux debug
[`Results` section][results], even when the program selected none for writing.
The driver parses the start and count from the logged 512-byte sector pairs
as text. It never runs a command from the log. The `testdisk_deep_selected`
column counts the data partitions in the final [write preview][preview].
Rescue retains surviving table entries alongside its discoveries. Its
`/cmd` analysis with the specified architecture returned the same partitions as
`inspect --deep` on these cases.

Three examples explain the differences in the deeper searches. All three
volumes began at byte 1,048,576.

* **FAT32.** In GPT mode TestDisk found the correct range and another
  starting at byte 1,051,648, the sector 6 backup. Both overlap and neither
  was selected. MBR mode found only the correct range.
* **exFAT.** The embedded volume retained a zero partition offset from
  `mkfs.exfat`. [TestDisk's exFAT reader][exfat] adjusts for the twelve-sector
  backup when the stored start agrees with its position or when a standalone
  volume starts at zero. GPT mode returned byte 1,054,720. MBR mode missed
  this volume. Rescue checked the boot region and allocation metadata.
* **ext4.** The [ordinary superblock probe][probe] reads 1,024 bytes into its
  candidate. [Backup recovery][ext] subtracts the group displacement from
  that candidate start. Both modes reported byte 1,047,552. GPT mode also
  found the correct start and selected neither overlapping result.

## What changed after v0.5.1

In nine cases the filesystem primary and its partition entry were missing
together. The v0.5.1 build found the volume from surviving metadata but
rejected its start in `rebuild`. Seven could be rebuilt after a separate
`repair-boot` operation. The two ext4 cases still lacked a readable primary.

With `--backup-record`, all nine tables could be rebuilt directly while
preserving damaged filesystem bytes. This includes the MBR case with an
intact FAT12 primary and a lost second NTFS partition. Every rebuild supplied
all intended offsets and any MBR active or logical flags explicitly.
Use the recovered start
in `--volumes` and the absolute address of the [surviving metadata](deep-backups.md)
in `--backup-record`. For the FAT32 example above the driver checked these
operations on successive copies.

```sh
rescue inspect disk.img --deep
rescue rebuild disk.img --scheme gpt --volumes 1048576 \
  --backup-record 1051648 -o new.img
rescue inspect new.img --deep
rescue fs-copy new.img --use-backup --offset 1048576 --length 67108864 -o files
rescue verify files
```

The driver also required **22 refusals** without an output file. Nine trials
moved the supplied address one sector forward. Seven retained a conflicting
serial number in a damaged primary. Two FAT32 trials supplied competing
backups. Two ext4 trials corrupted the backup checksum and two retained a
conflicting primary UUID. [Read-only access](fs-backup.md) also rejected the
conflicting boot records.

Two single-copy GPT fixtures had valid CRCs but either a 128-byte entry array
or a revision field set to 2.0. The v0.5.1 repair copied both. TestDisk
[rejects the small array and warns on an unfamiliar revision][gpt].
Rescue now warns during inspection and refuses both as repair donors. A third
case supplied two valid GPTs with different partition names. Rescue refused
to choose between them.

## Byte and file checks

* Six `repair-gpt` runs reproduced the undamaged whole-image SHA-256.
  For each side the driver erased the header and array, corrupted the header
  CRC, or changed an array byte without updating the CRC.
* Six ordinary rebuilds covered a lost MBR, missing EBR link, missing EBR
  signature, missing logical data entry, lost GPT and two invalid GPT header
  CRCs. Across those and the nine backup-based rebuilds the driver compared
  every byte outside the allowed table regions. These were bytes 446–511 in
  sector zero and, for logical volumes, the same bytes in new [EBRs](mbr.md).
  GPT copies also allowed changes in LBAs 1–33 and the final 33 sectors.
* Seven [backup reads](fs-backup.md) recovered the file before boot repair.
  On separate copies `repair-boot` then restored the original volume bytes.
  The two ext4 files were checked independently on exact slices using
  read-only `debugfs -c -s 8193 -b 1024`. Rescue's ext reader still requires a
  usable primary superblock.
* Both programs exported **36 matching files** from the resulting copies.
  Rescue verified each manifest. The driver compared the saved bytes directly
  with the generated originals. In four cases TestDisk's
  `partition_i386,advanced,6,list` selected the preceding EBR link. The
  [link and logical entry share an order][ebr] and [selection stops at the
  first match][slot]. The driver confirmed that diagnostic, then used
  `partition_none` on a separate exact slice for the C export. These rows
  say `slot+slice`. Rescue accessed all 36 by slot.

The CSV uses space-separated `offset+length` byte ranges in ascending order.
The expected file digests follow the same order. The before columns use
TestDisk `-lu` and Rescue `inspect`, excluding extended containers and the
protective MBR. The after columns check the reconstructed table before any
boot repair. Blank range cells indicate no reported data partition or no
output for a refused operation.

## Reproduce on Linux

Use Python 3.11 or later, dosfstools, mtools, e2fsprogs, ntfs-3g and
exfatprogs. The reference used exfatprogs 1.2.9 and TestDisk 7.3-WIP at
[`1656893508ab347212b9694e3fef40e6c26c3be4`][pin], built without curses
and with ext2fs and NTFS-3G enabled. See the
[build instructions](filesystem-comparison.md#reproduce-on-linux).

```sh
cargo build --locked --release
python3 -B tools/compare_partition_recovery.py partition-run \
  --rescue target/release/rescue --testdisk /path/to/testdisk/src/testdisk
diff -u docs/comparison/partition-recovery.csv partition-run/partition-recovery.csv
```

Supply a new report directory. To check the old behavior use `--baseline`
with the v0.5.1 binary and a different directory. Each run writes a CSV and
`versions.json` with binary, source-image and CSV hashes. Formatters can vary
volume identifiers and timestamps. The driver records C search differences
for review by CSV diff. Unexpected Rescue ranges, damaged outputs, failed
exports and incomplete runs stop the comparison.

These cases use regular files only. The driver never mounts a filesystem,
accepts an input disk or asks TestDisk to write a table. The comparison leaves
interactive partition choices, C writes, 4 KiB sector recovery, partition
padding, large or truncated images and recovery after data reuse untested.

[pin]: https://github.com/cgsecurity/testdisk/tree/1656893508ab347212b9694e3fef40e6c26c3be4
[results]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/godmode.c#L1495-L1525
[preview]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/tpartwr.c#L57-L82
[exfat]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/exfat.c#L96-L123
[probe]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/analyse.c#L279-L297
[ext]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/ext2.c#L111-L150
[gpt]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/partgpt.c#L279-L314
[ebr]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/parti386.c#L730-L773
[slot]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/adv.c#L243-L255
