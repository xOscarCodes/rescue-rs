# Control Rescue with an MCP client

The standalone `rescue` executable includes a Model Context Protocol server. A client launches a local process and exchanges newline-delimited JSON-RPC over standard input and output. No desktop session, network listener, cloud service or API key is required by Rescue. The tools invoke the same Rust engine as the CLI. They do not operate windows, press buttons or change a running desktop session.

## Start with read-only access

Create a dedicated directory containing only the inputs the client may read. Keep all parts of a numbered EWF set together. Point your MCP client at the absolute path of the executable. This example uses the common JSON configuration format.

```json
{
  "mcpServers": {
    "rescue": {
      "command": "/opt/rescue/rescue",
      "args": ["mcp", "--source-root", "/mnt/evidence/case-17"]
    }
  }
}
```

For Windows use a command such as `C:\\Rescue\\rescue.exe` and an existing input directory such as `E:\\Cases\\17` in JSON. In a client using TOML, the corresponding configuration looks like this.

```toml
[mcp_servers.rescue]
command = "/opt/rescue/rescue"
args = ["mcp", "--source-root", "/mnt/evidence/case-17"]
```

A useful first instruction for the client is “List the images. Inspect disk.dd, then scan for JPEG and PNG files. Report the count, sizes and integrity levels and stop before recovery.” Change the filename to one in the input directory.

## Allow recovery

Give the process an existing **separate, non-nested output directory** on another drive. Use both `--output-root` and `--allow-writes` in the launch configuration, then restart the client. Only the person configuring the process can grant this capability. Supplying an output directory alone grants read access to its contents.

```json
{
  "mcpServers": {
    "rescue": {
      "command": "/opt/rescue/rescue",
      "args": [
        "mcp", "--source-root", "/mnt/evidence/case-17",
        "--output-root", "/mnt/recovery/case-17", "--allow-writes"
      ]
    }
  }
}
```

The client can now create files, directories, whole-image copies, reports and models. Allow ample free space. Set per-operation limits and use OS quotas if needed. Repairs create a complete new raw image. Outputs must be new. Only `rescue_acquire` with `resume=true` continues writing into an existing compatible, interrupted acquisition. `rescue_recover` with `continue_from` reads the old run and creates a new directory.

## Try a recovery

The second column contains the tool arguments as JSON. Substitute the actual job ID returned by the server. Wait for each job before starting the next.

| Tool | Example arguments | Result |
| --- | --- | --- |
| `rescue_files` | `{}` | Input directory entries |
| `rescue_inspect` | `{"image":"disk.dd"}` | Partition records, scheme and any warnings |
| `rescue_scan` | `{"image":"disk.dd","formats":["jpg","png"],"background":true}` | Job ID for a dry run |
| `rescue_status` | `{"job_id":2,"offset":0,"limit":20}` | Progress, status, records and next offset |
| `rescue_recover` | `{"image":"disk.dd","formats":["jpg","png"],"output":"photos","max_files":200,"max_output_bytes":"2147483648"}` | Findings, SHA-256 digests and summary |
| `rescue_verify` | `{"dir":"@output/photos"}` | Completed status, number checked, failures and extras |
| `rescue_dfxml` | `{"dir":"@output/photos","output":"photos.xml"}` | Verified DFXML export |
| `rescue_files` | `{"path":"@output/photos"}` | Saved filenames |

Run `tools/list` in the client to discover available operations and their schemas. CLI names use the `rescue_` prefix, with hyphens converted to underscores. For example, `fs-recover` becomes `rescue_fs_recover`. Field names use underscores too. File arguments are relative to the source directory, with forward slashes. Use `@output/` to read prior output. The directory aliases `@source` and `@output` address the two roots themselves. Written filenames are relative to the output directory. The `path` argument of `rescue_fs_copy` selects a path inside the disk image. Use the record ID from the same snapshot and volume for filesystem recovery. Use `rescue_identify` with the `image` field for a single raw file. Use `rescue_identify_tree` with `dir` for a folder. Use [`rescue_fidentify`](identify.md#use-fidentify-syntax) with `inputs` to check several files or trees, restrict the search with `hints` and request embedded times. `rescue_metadata` reads naming hints and dates. `rescue_organize` writes a separate named collection. For `rescue_write_layout`, supply a relative filename in `map` containing the entire [layout plan](manual-layout.md).

- `background=true` returns immediately. Poll `rescue_status` for `running`, `cancelling`, `cancelled`, `failed` or `completed`. One operation can run at a time. Only the two newest jobs remain available. Send `rescue_cancel` with `job_id` to request cancellation. A client can also send `notifications/cancelled` for a pending foreground call. Closing stdin cancels active work. Completed files may remain.
- `offset` in listings and status responses is a pagination cursor. In recovery commands it is a byte address. Follow `next_offset` until it is null. A running job may produce additional results later. The server accepts unsigned integers or decimal strings and returns integers above 2^53 − 1 as strings.
- Each request is limited to 1 MiB. For large assembly maps, supply a relative JSON filename. Maps with over 256 runs return separate paged records and a summary with `fragment_count`. Inspection previews up to 16 warnings. Check `warnings_truncated` and `warning_count`.
- Pages default to 64 records and allow up to 256, subject to a 32 KiB serialized-record budget. Retention is limited to 32 MiB per job. Check `truncated`, `retained` and `total_records`. Oversize summaries and records can be replaced with a truncation marker. Use the CLI or the saved manifest for a full record. Protocol errors and tool execution errors are distinct. Check `isError` as well as job status.

For deleted NTFS records, `rescue_fs_list` can include `recoverable_percent` and `lost_bytes`. Strict `rescue_fs_recover` rejects reused clusters. To explicitly export the surviving parts, pass `partial_ntfs: true` together with the record ID and a new output path. The [partial recovery report](ntfs.md) includes the number of bytes replaced by zeros.

## Compatibility scripts

Use the same restricted paths, job controls and quotas as the native commands. On a regular image-only connection the server advertises 22 tools by default and 50 with writes enabled. A disk grant changes that count.

| Tool | Example arguments |
| --- | --- |
| `rescue_testdisk` | `{"image":"disk.dd","script":"partition_gpt,advanced,3,list,recursive,fullpathname"}` |
| `rescue_testdisk` | `{"image":"disk.dd","script":"partition_gpt,advanced,3,boot"}` |
| `rescue_testdisk_copy` | `{"image":"disk.dd","script":"partition_gpt,advanced,3,copy","output":"slot3.dd","max_output_bytes":"8589934592","background":true}` |
| `rescue_testdisk_copy` | `{"image":"disk.dd","script":"partition_gpt,analyse,backup","output":"partition.log"}` |
| `rescue_testdisk_copy` | `{"image":"disk.dd","script":"partition_gpt,analyse,search,write","output":"gpt-copy.dd","max_files":1,"max_output_bytes":"8589934592","background":true}` |
| `rescue_testdisk_copy` | `{"image":"disk.dd","script":"partition_gpt,advanced,3,undelete,allundelete","output":"deleted","max_files":200,"background":true}` |
| `rescue_scan` | `{"image":"disk.dd","photorec_cmd":"partition_none,fileopt,everything,disable,png,enable,search"}` |

Check the volume number with `rescue_inspect` first. [TestDisk scripts](testdisk-cmd.md) that save files require the separate write tool. Use `rescue_testdisk` with `partition_gpt,analyse,search` to review the layout first. Table changes require `rescue_testdisk_copy` and enough space for the whole disk image. The script cannot grant itself write access, even with `noconfirm`. A backup creates one new log file. A `copy` command creates a new partition image with a digest and can include unallocated bytes. A directory export produces a tree suitable for `rescue_verify`. To save a [PhotoRec selection](photorec-cmd.md), pass `photorec_cmd` and `output` to `rescue_recover`. Scripts accept neither host paths nor shell commands.

### Repair copies and use PhotoRec compatibility

| Tool | Example arguments |
| --- | --- |
| `rescue_scan` | `{"image":"disk.dd","formats":["ogg","tar"],"photorec_compat":true}` |
| `rescue_recover` | `{"image":"volume.dd","photorec_cmd":"partition_none,wholespace,search,status=unformat","output":"orphaned","max_files":500,"max_output_bytes":1073741824}` |
| `rescue_scan` | `{"image":"disk.dd","photorec_session":"saved/photorec.ses","sector_size":512}` |
| `rescue_recover` | `{"image":"disk.dd","output":"archives","formats":["tar"],"tar_blocking_factor":20}` |
| `rescue_rebuild` | `{"image":"disk.dd","scheme":"gpt","volumes":[1048576],"backup_record":[1051648],"output":"table.dd"}` |
| `rescue_testdisk_copy` | `{"image":"fat.dd","script":"partition_none,advanced,boot,backupfat","output":"repaired.dd","max_files":1,"max_output_bytes":67108864}` |
| `rescue_replay_journal` | `{"image":"ext.dd","external_journal":"journal.dd","output":"replayed.dd","background":true}` |

- Use `status=unformat` on a FAT volume after a quick format. With `rescue_scan`, omit the output argument for a dry run. Every output is estimated. This [directory pass](photorec-cmd.md#recover-from-a-quick-fat-format) is independent of signature filters.
- For a [saved session](photorec-session.md), choose the image and sector size explicitly. Check they match the original disk before using `rescue_scan` or `rescue_recover`. The server ignores the device name from the session. The session and image must both be within authorized roots.
- Use `photorec_compat` for [more permissive estimates](photorec-fallback.md). A verified hash tells you what was saved. It does not establish the true end of an incomplete file. Supply `tar_blocking_factor` only when the physical record size is known.
- In `rescue_rebuild`, list **all** selected starts and take backup positions from `rescue_inspect` with `deep` enabled. The [partition table rebuild](mbr.md) leaves boot records as found. A scripted repair writes a separate full-length image. Keep the source and use a fresh destination for each operation.
- After a volume moves, call `rescue_fs_list` on the new image and use the new IDs. A FAT directory entry ID is an absolute disk address.
- For `rescue_replay_journal` on a partition, pass `offset` and `length` in bytes from `rescue_inspect` to constrain the filesystem. The output still includes the whole disk.
- Both inputs for [external journal replay](extjournal.md) are regular files subject to the same path restrictions. The log must belong only to the selected filesystem. Inspect the new output unmounted.

## Optional whole-disk acquisition

Ordinary sessions can only access image files. Even `--allow-writes` alone grants no physical disk access. If the operator needs a physical copy, first run `rescue devices` outside the client. Grant a specific offline disk by appending `--allow-device` followed by its exact reported path to the launch arguments. Repeat for each disk. This exposes `rescue_devices` with only the selected records. Restart after a device change. The grant is sensitive. Keep media attached and the source offline and write-protected.

With both an output root and `--allow-writes`, the same grant enables `rescue_acquire_disk`. For a disk granted as `/dev/sdb` the call `{"disk":"/dev/sdb","output":"capture","background":true}` creates a full copy under the output root. Ensure this is on independent storage. After success, use `@output/capture/image.dd` for recovery. The copy can contain **all** data visible on the device. See [the acquisition guide](acquire.md) for limits on identity checks and storage topology.

## Keep the case private

Use trusted directories and parent directories. Never expose a home directory or a live system disk. The client cannot change the configured roots, pass arbitrary shell commands or select a device outside an explicit grant. Path checks reject traversal, symlinks, Windows reparse points and special files. These checks assume stable, dedicated directories. Keep other writers, hard links to unrelated files, mount points and untrusted processes out of the tree. Use OS isolation if the client or local environment is untrusted.

A remote AI service may receive filenames, metadata, hashes, error text and tool results through your chosen client. A disk image can contain misleading filenames or embedded instructions. Treat every returned value as untrusted data. Review proposed writes and use a local client when evidence cannot leave the machine.

The [interoperability test](../tools/mcp_smoke.py) uses the official Python MCP SDK and the bundled sample. It checks discovery, a complete recovery, progress, pagination, permissions and verification. Run it in a Python environment with `mcp>=1.22,<2` installed.

```sh
python3 tools/mcp_smoke.py target/release/rescue
```

## Check repairs with independent tools on Linux

The [recovery test](../tools/mcp_recovery.py) uses the official SDK and creates temporary regular images. Run it with Python 3.11 or later, the SDK above, util-linux (`sfdisk`), dosfstools, mtools, e2fsprogs, NTFS-3G and a trusted [TestDisk build](../NOTICE). Allow about 500 MiB of temporary space on a filesystem that supports sparse files.

```sh
python3 tools/mcp_recovery.py target/release/rescue --testdisk /path/to/testdisk
```

- Cancel a running scan of a sparse 4 GiB file. Check that the client can continue, the input metadata is unchanged and the output directory is empty.
- Damage each GPT header and entry array in turn. Compare every recovered image with its original and check both partition ranges with TestDisk, `sfdisk` and Rescue. Repeat through `rescue_testdisk_copy`. Check that losing both headers, exceeding the quota or reusing an output name prevents publication.
- Quick-format a FAT12 image. Preview both estimates, enforce the byte quota, then verify the saved manifest and compare every byte with the two original files.
- Erase the main FAT32 boot record. Read through the backup, copy and verify the tree, recover a deleted file and compare the repaired image with its original. Check it with `fsck.fat`, then repeat the repair, listing and undelete through TestDisk scripts. Embed the damaged volume at 1 MiB, rebuild the GPT from its backup boot sector, list new record IDs and recover the deleted file again.
- Replay two committed ext4 transactions from a separate journal image. Compare the output with `e2fsck -E journal_only` outside the separately checked primary superblock. Require identical input digests and refusal of out-of-scope or incorrect journals.
- On each of three NTFS geometries, erase the beginning of the master file table, its mirror or both boot records. Compare the recovered file with the original using Rescue and `ntfscat`. The MFT repairs must reproduce the entire image. Boot reconstruction can recreate geometry but cannot replace lost startup code.

These fixtures exercise the CLI through a local MCP client. They require no device grant or mounted volume.
