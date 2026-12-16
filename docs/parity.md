# TestDisk and PhotoRec workflow coverage

Rescue is a partial Rust port. The tables map user tasks to the [Rescue CLI](../src/main.rs).
A dash means the task has no direct equivalent. Review the last column before choosing a command.
A volume signature can support discovery even when the filesystem cannot be browsed or repaired.
All Rescue repairs publish a new image and leave the source unchanged.

The comparison uses the [revision in NOTICE](../NOTICE). The [source inventory](#source-inventory)
lists entry points, including features gated by libraries or build options. The
[format inventory](formats.md) compares signature bytes and the [callback inventory](callbacks.md)
compares evidence used to determine file lengths. None of these counts measures the proportion
of files that would be recovered from a damaged drive.

## TestDisk

| Workflow and C evidence | Rescue | Scope and differences |
| --- | --- | --- |
| Run a recovery script [testdisk.c] [adv.c] [tanalyse.c] | `testdisk`, `testdisk-copy` | [Command compatibility](testdisk-cmd.md) covers analysis, backups, partition imaging, backup-based listing, superblock search, filecopy, allundelete, metadata repairs and boot reconstruction on typed MBR slots. Explicit MBR and GPT scripts can write [supported partition layouts](testdisk-cmd.md) on a new whole-disk copy. Writes require a fresh destination. [Temporary partition ranges and types](testdisk-selection.md) affect a single command. The [classic argument forms](aliases.md) include listing and explicit exports. Interactive menus and in-place modifications are excluded. |
| Select a disk or image and create an image [hdaccess.c] [hdwin32.c] [ewf.c] [dimage.c] | `devices`, `acquire-disk`, `acquire`, `export` | [Acquisition](acquire.md) accepts regular files, Unix block devices and explicitly selected enumerated whole disks. Analyze seekable raw images or the first E01, Ex01 or S01 segment. Export a partition by byte range. Direct live analysis and HPA/DCO warnings from [hiddenn.c] are absent. |
| List partitions and select architecture [testdisk.c] [chgarch.c] | `inspect` | Auto-detect GPT, MBR with EBR chains, Apple, Sun, Humax, Xbox and [other disklabels](legacy.md). A standalone volume can be checked at offset zero. [Force a reader or display CHS](architecture.md) without modifying stored geometry. |
| Analyse, Quick Search, Deeper Search [tanalyse.c] [godmode.c] [analyse.c] | `inspect` | `--deep` checks logical sector boundaries. Review overlapping candidates. Search order and [backup metadata inference](deep-backups.md) differ. [Disk tests](../tests/disk.rs) and [label tests](../tests/legacy.rs) cover selected layouts. |
| Recognize storage metadata [md.c] [lvm.c] [zfs.c] [vmfs.c] [gfs2.c] | `inspect` | [Additional probes](../tests/more_disk.rs) cover MD 0.90 and 1.0–1.2 members, LVM1, ZFS boot headers, VMFS, GFS2, HPFS, OS/2 Boot Manager, NetWare, SysV4, Reiser4 and legacy swap. A result marked `header` covers metadata only. Rescue does not assemble arrays or pools. |
| Write a table [tpartwr.c] [parti386.c] [partgptw.c] | `repair-gpt`, `rebuild`, `write-layout` | Supply an [explicit MBR or GPT plan](manual-layout.md), restore one damaged GPT copy or [build a new table](../src/disk/rebuild.rs) from selected starts. Use [explicit alternate records](mbr.md#rebuild-when-the-primary-volume-header-is-lost) for missing primary headers. The [damaged-table comparison](partition-recovery.md) checks the copies with TestDisk. The latter accepts FAT, exFAT, NTFS, ext and XFS volumes, up to four MBR primary entries or 128 GPT entries. [MBR options](mbr.md) accept up to 512 logical volumes, type overrides and an active primary. The inferred layout cannot recover original padding. |
| Save or reload partition selections [savehdr.c] [tload.c] | `save-backup`, `backup-index`, `load-backup`, `save-headers` | [TestDisk-compatible logs](backup.md) can restore selections for inspection. Writing a table is a separate operation. |
| Install MBR code or clear the table [tmbrcode.c] [tdelete.c] | `restore-mbr-code`, `clear-mbr` | [Legacy MBR operations](mbr-ops.md) work only on unambiguous whole-image copies. The upstream hooks are in [parti386.c]. |
| Advanced, List and Undelete [adv.c] [dirpart.c] [ntfs_udl.c] | `fs-list`, `fs-recover` | Browse [FAT and exFAT](fatvol.md), [NTFS](ntfs.md), [ext](ext.md) and [ReiserFS](../src/reiser.rs). Recover by record ID, optionally [browsing from a verified backup](fs-backup.md). Deleted results require surviving metadata. An individual [partial export](ntfs.md) can zero-fill reused NTFS clusters with explicit consent. ReiserFS browsing covers live 3.5 and 3.6 records. Reiser4 in [rfs.c] is a detection path. |
| Deleted files in a FAT root [fat_dir.c] | `deleted`, `undelete` | The [root-only reader](../src/fat.rs) assumes contiguous free clusters on FAT12/16/32. Use the general filesystem commands for nested entries. |
| Copy a tree or selection [dir.c] [dirn.c] [ntfs_udl.c] | `fs-copy` | [Batch export](fs-copy.md) uses Rescue's filesystem records and recovery checks. See the [listing and export comparison](filesystem-comparison.md), including NTFS `allundelete`. |
| Restore a boot record [fat32.c] [texfat.c] [tntfs.c] | `repair-boot` | [One valid donor](boot.md) is required. Rust restores a supported FAT32 boot group including eligible FSInfo and third-sector repairs, one NTFS sector or a 12-sector exFAT region. |
| Rebuild a FAT boot sector or repair the FAT [fat1x.c] [fat32.c] [fat_adv.c] | `rebuild-fat`, `compare-fat`, `repair-fat`, `init-fat-root` | [Boot reconstruction](../src/boot/fat/rebuild.rs) needs matching FAT12/16/32 tables and directory evidence. [Mirror repair](../src/boot/fat.rs) requires an unambiguous donor. [Expert root initialization](fat-root.md) requires an erased fixed FAT12/16 root. |
| Repair MFT [ntfs_fix.c] | `check-mft`, `repair-mft` | Compare the [mirrored prefix](../src/ntfs/mft.rs) only. The normal span is the larger of one cluster and four records. An ambiguous donor or damage beyond that span calls for separate investigation. |
| Reconstruct an NTFS boot sector [ntfs_adv.c] | `inspect-ntfs`, `rebuild-ntfs` | [Reconstruction](ntfs-rebuild.md) requires corroborating records, a root index and exact bounds. |
| Search for alternate ext superblocks [ext2_sbn.c] [ext2_sb.c] | `ext-superblocks` | [Locate and validate](ext-search.md) primary and backup records. Restoring metadata requires a separate filesystem checker. |
| Restore HFS or HFS+ volume headers [thfs.c] | `repair-hfs` | [Repair](hfs-repair.md) requires a single plausible donor and exact volume bounds. |

The presence of a C writer function can be misleading. [partmac.c], [partsun.c],
[parthumax.c] and [partxbox.c] return an error for real writes. [partnone.c] has
no writer. TestDisk links the GPT implementation in [partgptw.c]. PhotoRec links
the stub in [partgptro.c]. See the build rules in [Makefile.am].

## PhotoRec, QPhotoRec and fidentify

| Workflow and C evidence | Rescue | Scope and differences |
| --- | --- | --- |
| Parse a recovery command [phcli.c] [poptions.c] | `scan`, `recover` | [PhotoRec scripts](photorec-cmd.md) select architectures, original slots, families, alignment and space filters. Compare [partition selection and geometry](architecture.md) with the upstream tools. |
| Choose families and custom signatures [phcli.c] [file_list.c] [file_sig.c] | `formats` | Filtering uses `--formats`. Rescue has different defaults. `--extended` includes weaker estimates. [Compatibility mode](photorec-fallback.md) adds more permissive checks for partially surviving headers. `--signature-file` reads an explicit [subset of the signature syntax](custom-signatures.md). |
| Search a partition, whole disk or free space [phcli.c] [photorec.c] | `scan`, `recover` | Select a byte range with `--offset` and `--length` or scan a volume with `--unallocated`. The upstream filters cover FAT, exFAT, NTFS and ext. [Rust](../src/filesystem.rs) adds HFS+ and ReiserFS filters and scans free runs independently. |
| Validate data and recover fragments [poptions.c] [phbf.c] [psearchn.c] | `scan`, `recover` | [Bounded fragment searches](fragments.md) cover selected JPEG, PNG, gzip, ZIP and Ogg files. `--partial` can keep some truncated results. The [block estimate mode](photorec-cmd.md#block-estimates) covers 134 families. Block alignment, skip rules, brute-force passes and handling of corrupt files differ. |
| Target ext block groups [ext2grp.c] | `ext-ranges`, `scan`, `recover` | [Select whole block groups](ext-search.md) by group or inode, optionally intersecting free space. The [script mode](photorec-cmd.md#indirect-blocks) uses the [psearchn.c] pointer pattern with additional payload validation for selected families. |
| Unformat FAT [fat_unformat.c] | `unformat-list`, `unformat-recover`, `scan`, `recover` | [Script and session imports](photorec-cmd.md#recover-from-a-quick-fat-format) run the FAT directory pass in isolation. [Orphan directory reconstruction](fat-unformat.md) estimates contiguous files when allocation chains have been lost. |
| Continue recovery [sessionp.c] [phrecn.c] | `recover`, `remaining` | [Saved PhotoRec sessions](photorec-session.md) provide ranges and a cursor on an explicitly selected image. Exact in-memory state cannot be restored. [Native continuation](resume.md) replays a scan, compares the saved prefix and writes to a fresh destination. [Remaining bytes](remaining.md) can be exported from completed runs. |
| Name and report results [photorec.c] [filegen.c] [json_log.c] [dfxml.c] | `recover`, `dfxml`, `metadata`, `organize` | [DFXML export](dfxml.md) includes checked file lengths, byte runs and SHA-256. [Organization](organize.md) can prefix names and set time-zone-aware modification times on new copies for supported formats. |
| Identify individual files [fidentify.c] | `fidentify`, `identify`, `identify-tree` | [Check labels](identify.md) using upstream selectors, directory traversal, size reporting and embedded dates. [Header-only results](identify-legacy.md) have no integrity rating. The [plain identification checks](identify-raw.md) compare unrestricted and selected headers. Dates, length checks and parser precedence can differ. |
| Desktop recovery [qphotorec.cpp] [qpsearch.cpp] | [Desktop](../desktop/README.md) | Select an image, range, destination and file types. The Tauri app has its own controls and output. The [PhotoRec dialog](../desktop/README.md#photorec--fat-recovery) previews scripts, saved searches and FAT batches. TestDisk scripts run through the CLI and MCP. Interactive Qt and ncurses menus differ. |

## Additional Rust workflows

| Purpose | Rescue | Scope |
| --- | --- | --- |
| Check saved files | `verify` | Verify output against the run manifest. A digest cannot establish that the original file was intact. |
| Recover from known byte ranges | `assemble` | Join a [supplied list of runs](guide.md#assemble-known-ranges) and optionally test permutations. |
| Read HFS+ or HFSX and replay journals | `fs-list`, `fs-recover`, `replay-journal` | [Live HFS records](hfs.md), [HFS+ journal replay](hfsjournal.md) and [internal or single-user external ext3/4 journal replay](extjournal.md) extend the upstream directory and repair paths. |
| Label findings and automate local tasks | `train`, `mcp` | A [local classifier](../src/ai.rs) and Model Context Protocol integration are Rescue additions. |

## Priorities for further comparison

1. **Recovery correctness.** Run the [comparison harness](../tools/compare.py) on controlled fixtures. Investigate missing and extra starts, then compare copied bytes, end positions and rejected candidates. Include adjacent files, corrupt headers, reused clusters and fragments. A matching extension alone is weak evidence.
2. **Recoverability after damage.** Test lost primaries, two corrupt boot records, missing EBR links and conflicting mirrors. Prioritize NTFS boot reconstruction, ext alternate superblocks, HFS header restoration and partition reconstruction from backups. Check the source hash and every modified range in the output copy.
3. **Long recovery runs.** Compare replayed and uninterrupted recovery on large images, including retries under disk pressure. Exercise FAT unformat, ext targeting and metadata extraction with known source trees. Keep filenames from untrusted data separate from output path decisions.

## Reproduce the inventory

Use Python 3.9 or later and an unpacked source tree at the revision in NOTICE. Run from the Rescue root.

```sh
python3 tools/parity.py /path/to/testdisk --check
cargo build --locked
python3 -B tools/inventory.py /path/to/testdisk --check
```

The [workflow check](../tools/parity.py) verifies a digest of the upstream C and C++ sources and build rules,
compares every Rescue subcommand with the second column of the tables, checks local evidence
links and reproduces the appendix. It reads source text and never runs the upstream programs.
The format check also runs the local Rescue CLI. Review the descriptions manually when behavior
changes. To regenerate just the appendix use `python3 tools/parity.py /path/to/testdisk --write`.

<!-- tools/parity.py -->

## Source inventory

Extracted from the [upstream tree](https://github.com/cgsecurity/testdisk/tree/1656893508ab347212b9694e3fef40e6c26c3be4/src/) at `1656893508ab347212b9694e3fef40e6c26c3be4`. Conditional branches are included even when a build disables them.

| Dispatch | Identifiers in source |
| --- | --- |
| Partition choices in [chgarch.c] | `gpt`, `humax`, `i386`, `mac`, `none`, `sun`, `xbox` |
| Search calls in [analyse.c], [godmode.c] and [partnone.c] without the `recover_` prefix | `APFS`, `BeFS`, `BSD`, `btrfs`, `cramfs`, `exFAT`, `EXT2`, `f2fs`, `FAT`, `FATX`, `gfs2`, `HFS`, `HFSP`, `HPFS`, `i386_logical`, `ISO`, `JFS`, `Linux_SWAP`, `LUKS`, `LVM`, `LVM2`, `MD`, `MD_from_partition`, `netware`, `NTFS`, `OS2MB`, `ReFS`, `rfs`, `sun_i386`, `sysv`, `ufs`, `VMFS`, `WBFS`, `xfs`, `ZFS` |
| Directory readers in [dirpart.c] | `exfat`, `ext2`, `fat`, `ntfs`, `reiser` |
| Free-space filters in [photorec.c] | `exfat`, `ext2`, `fat`, `ntfs` |
| Rescue [filesystem enum](../src/filesystem.rs) | `Exfat`, `Ext`, `Fat`, `Hfs`, `Ntfs`, `Reiserfs` |

The next rows identify PhotoRec modules worth comparing for metadata handling. They count files with a direct assignment to `file_recovery` or `file_recovery_new`, excluding literal zero and NULL. A module can include disabled code, several formats or hints excluded from carving.

- `file_rename` appears in 24 modules under `file_*.c`, including `d2s`, `dir`, `doc`, `exe`, `exs`, `ext`, `gz`, `lzh`, `m2ts`, `mft`, `mlv`, `mov`, `nds`, `par2`, `pdf`, `pf`, `pzh`, `qbb`, `r3d`, `rpm`, `txt`, `wld`, `xml`, `zip`.
- `time` appears in 26 modules under `file_*.c`, including `arj`, `asf`, `cow`, `ddf`, `dir`, `dpx`, `ds2`, `dss`, `dump`, `exe`, `fits`, `gz`, `journal`, `jpg`, `orf`, `pdf`, `prc`, `pyc`, `reg`, `rw2`, `sp3`, `steuer2014`, `tiff_be`, `tiff_le`, `txt`, `wdp`.

### Command parsers

The three entry points compare these options directly with `argv[i]`. The table keeps the slash forms and any distinct dash-only names.

| Program | Direct option comparisons |
| --- | --- |
| [testdisk.c] | `-l`, `-lu`, `/?`, `/all`, `/backup`, `/cmd`, `/debug`, `/direct`, `/dump`, `/h`, `/help`, `/list`, `/log`, `/logname`, `/nolog`, `/nosetlocale`, `/safe`, `/saveheader`, `/v`, `/version` |
| [phmain.c] | `/?`, `/all`, `/cmd`, `/d`, `/debug`, `/direct`, `/h`, `/help`, `/log`, `/logjson`, `/logname`, `/nolog`, `/nosetlocale`, `/v`, `/version` |
| [fidentify.c] | `/?`, `/check`, `/h`, `/help`, `/time`, `/v`, `/version` |

These are literal arguments to `check_command` grouped by source file. Trailing comma separators and repetitions are removed. The links go to the first such call. This index omits numeric parameters, dynamically matched names and interactive keys. It does not describe valid command sequences.

| Parser | Literal tokens |
| --- | --- |
| [adv.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/adv.c#L216) | `addpart`, `boot`, `copy`, `list`, `superblock`, `type`, `undelete` |
| [chgarch.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/chgarch.c#L111) | `ask_type` |
| [dirpart.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/dirpart.c#L179) | `filecopy`, `fullpathname`, `recursive` |
| [fat1x.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/fat1x.c#L142) | `dump`, `initroot`, `list`, `rebuildbs`, `repairfat` |
| [fat32.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/fat32.c#L216) | `backupfat`, `dump`, `list`, `originalfat`, `rebuildbs`, `repairfat` |
| [fat_adv.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/fat_adv.c#L972) | `dump`, `list`, `noconfirm`, `write` |
| [geometry.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/geometry.c#L89) | `C`, `H`, `N`, `S` |
| [intrface.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/intrface.c#L84) | `list` |
| [ntfs_adv.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/ntfs_adv.c#L164) | `dump`, `list`, `noconfirm`, `write` |
| [ntfs_udl.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/ntfs_udl.c#L1630) | `allundelete` |
| [partgpt.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/partgpt.c#L418) | `S`, `s`, `T` |
| [parthumax.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/parthumax.c#L258) | `C`, `c`, `T` |
| [parti386.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/parti386.c#L1423) | `C`, `c`, `H`, `h`, `S`, `s`, `T` |
| [partmac.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/partmac.c#L289) | `S`, `s`, `T` |
| [partsun.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/partsun.c#L312) | `C`, `c`, `T` |
| [partxbox.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/partxbox.c#L228) | `S`, `s`, `T` |
| [phcli.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/phcli.c#L85) | `blocksize`, `disable`, `enable`, `everything`, `ext2_group`, `ext2_inode`, `fileopt`, `freespace`, `geometry`, `inter`, `options`, `search`, `wholespace` |
| [phrecn.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/phrecn.c#L242) | `status=ext2_off`, `status=ext2_off_bf`, `status=ext2_off_save_everything`, `status=ext2_on`, `status=ext2_on_bf`, `status=ext2_on_save_everything`, `status=find_offset`, `status=unformat` |
| [poptions.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/poptions.c#L54) | `expert`, `keep_corrupted_file`, `keep_corrupted_file_no`, `lowmem`, `mode_ext2`, `paranoid`, `paranoid_bf`, `paranoid_no` |
| [ppartseln.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/ppartseln.c#L132) | `inter` |
| [tanalyse.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/tanalyse.c#L81) | `backup` |
| [tdiskop.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/tdiskop.c#L63) | `advanced`, `analyse`, `analyze`, `delete`, `geometry`, `mbr_code`, `options` |
| [testdisk.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/testdisk.c#L483) | `list` |
| [texfat.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/texfat.c#L79) | `backupexFAT`, `dump`, `originalexFAT` |
| [thfs.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/thfs.c#L80) | `backuphfsp`, `dump`, `originalhfsp` |
| [tntfs.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/tntfs.c#L79) | `backupntfs`, `dump`, `list`, `noconfirm`, `originalntfs`, `rebuildbs`, `repairmft` |
| [toptions.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/toptions.c#L92) | `align`, `dump`, `expert`, `noalign`, `nodump`, `noexpert` |
| [tpartwr.c](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/tpartwr.c#L80) | `noconfirm`, `search`, `write` |

[Makefile.am]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/Makefile.am
[adv.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/adv.c
[analyse.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/analyse.c
[chgarch.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/chgarch.c
[dfxml.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/dfxml.c
[dimage.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/dimage.c
[dir.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/dir.c
[dirn.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/dirn.c
[dirpart.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/dirpart.c
[ewf.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/ewf.c
[ext2_sb.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/ext2_sb.c
[ext2_sbn.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/ext2_sbn.c
[ext2grp.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/ext2grp.c
[fat1x.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/fat1x.c
[fat32.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/fat32.c
[fat_adv.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/fat_adv.c
[fat_dir.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/fat_dir.c
[fat_unformat.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/fat_unformat.c
[fidentify.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/fidentify.c
[file_list.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_list.c
[file_sig.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_sig.c
[filegen.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/filegen.c
[gfs2.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/gfs2.c
[godmode.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/godmode.c
[hdaccess.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/hdaccess.c
[hdwin32.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/hdwin32.c
[hiddenn.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/hiddenn.c
[json_log.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/json_log.c
[lvm.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/lvm.c
[md.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/md.c
[ntfs_adv.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/ntfs_adv.c
[ntfs_fix.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/ntfs_fix.c
[ntfs_udl.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/ntfs_udl.c
[partgptro.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/partgptro.c
[partgptw.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/partgptw.c
[parthumax.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/parthumax.c
[parti386.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/parti386.c
[partmac.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/partmac.c
[partnone.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/partnone.c
[partsun.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/partsun.c
[partxbox.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/partxbox.c
[phbf.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/phbf.c
[phcli.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/phcli.c
[phmain.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/phmain.c
[photorec.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/photorec.c
[phrecn.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/phrecn.c
[poptions.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/poptions.c
[psearchn.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/psearchn.c
[qphotorec.cpp]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/qphotorec.cpp
[qpsearch.cpp]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/qpsearch.cpp
[rfs.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/rfs.c
[savehdr.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/savehdr.c
[sessionp.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/sessionp.c
[tanalyse.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/tanalyse.c
[tdelete.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/tdelete.c
[testdisk.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/testdisk.c
[texfat.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/texfat.c
[thfs.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/thfs.c
[tload.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/tload.c
[tmbrcode.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/tmbrcode.c
[tntfs.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/tntfs.c
[tpartwr.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/tpartwr.c
[vmfs.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/vmfs.c
[zfs.c]: https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/zfs.c
