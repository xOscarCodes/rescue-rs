# Acquire a raw image

Use `rescue acquire` to copy every byte of one explicitly named source into a new private directory. Work from the resulting `image.dd` for inspection and recovery. Other commands still take images as input.

**Keep the source offline and unchanged.** Put the destination on a different physical drive. Rescue does not unmount volumes or freeze writers. For irreplaceable data on visibly failing hardware, get specialist advice before reading it repeatedly. Use a hardware write blocker where preservation requires one.

## Discover and copy a whole disk

`rescue devices` lists OS-reported whole disks and their logical sector sizes. Choose the source independently and make it stable and offline before copying. Run `rescue acquire-disk /dev/sdb -o /mnt/recovery/session` only if `/dev/sdb` is the intended source. On macOS use an exact listed name such as `/dev/disk3`. In Windows PowerShell use a listed name such as `'\\.\PhysicalDrive2'`. Administrative read permission can be required. Rescue never prompts for elevation, unmounts volumes or writes to the input.

The whole-disk command uses the reported logical sector size and supports `--salvage` and `--resume`. It checks the device path and available identity before opening, after opening and after copying, and checks the prior bytes during resume. Device names are reusable. Some adapters expose no unique identifier. Do not swap media or rely on automatic detection to identify a safe target. OS metadata and direct node checks can identify some destinations backed by the source. Layered volumes, network paths and unusual mount arrangements can conceal a shared drive.

Linux discovery uses sysfs for capacity, sector size and disk sequence. It omits partitions, loops, RAID and device-mapper nodes. On Windows a fixed PowerShell query asks the local Storage provider for disk and partition metadata. Windows physical handles are read-only and allow shared access. macOS queries `diskutil` for physical disks and uses buffered block nodes. Only whole disks with a known size and supported sector size appear. Virtual setups may have no entries. Host-protected areas and firmware-hidden sectors are outside the accessible capacity. Discovery tests check OS metadata and simulated records. They cannot verify a physical connection or a failing disk.

### Destination checks

For a new acquisition, Rescue checks the directory that will contain the new folder. For a resume, it checks the acquisition folder itself, which may be a separate mount. You still need to verify the underlying drives independently.

* On Unix, both acquisition commands reject a destination whose filesystem device number matches the source block node. Linux also compares the backing devices that sysfs exposes for both paths, following partition parents, RAID members and device-mapper dependencies. Linux discovery requires the block node's major and minor numbers to match sysfs.
* On macOS, `acquire-disk` checks the destination volume and its APFS physical stores. If the volume identifies only an APFS container, Rescue queries the container and stops if it cannot identify the backing stores.
* On Windows, `acquire-disk` compares the destination with access paths reported for the selected disk's partitions. Some storage providers omit mount paths. Keep other writers away from the disk throughout acquisition.

## Copy and inspect

These examples assume a stable regular file and an existing private parent directory on another drive.

```sh
rescue acquire disk.img -o /mnt/recovery/session
rescue inspect /mnt/recovery/session/image.dd
```

* A source must be a nonempty regular file or an accessible Unix block device whose kernel driver reports a positive capacity via a seek to the end. Acquisition copies the physical bytes of a file even if its name ends in `.E01`. It does not decode containers or combine segments.
* Block support depends on the OS and driver. Linux block nodes commonly support seeking to the end. On macOS even a block node can fail to report its size this way. Character devices, including macOS raw character nodes, are unsupported. Use `acquire-disk` for listed Windows physical drives and macOS whole disks.
* `--sector-size` takes bytes. The default is 512. Use a power of two from 512 through 65536 matching the source logical sector size. Rescue does not discover this value. A block device's capacity must be a multiple of it. A regular file can end with a partial sector.
* Plan for the entire source length plus the map and reports. Use direct paths with no symlinks or Windows reparse points in any component. Control the source and destination directories throughout the run. Checks on paths and file types cannot protect against another process swapping directory entries during the operation.

## Handle read errors

The default stops on a read error. To explicitly permit substitution when continuing a stopped run, use

```sh
rescue acquire disk.img -o /mnt/recovery/session --resume --salvage
```

With `--salvage`, a recognized media I/O error on a 1 MiB read triggers up to three separate attempts per sector in that chunk. Only sectors still unreadable are replaced with zeros. At the end of a regular file only the remaining bytes are filled. Short successful reads are reassembled. Unexpected EOF, permission errors, unsupported operations and output errors stop the run. A disconnected device can also return media errors, so examine the failure count and map even if the run finished.

## Resume and verify

Use `--resume` only with your own incomplete acquisition, the same stable source and the same sector size. The destination must contain just the three working files below. Rescue acquires an exclusive lock on the metadata file, checks its contents and re-reads the source from byte zero. It compares the entire existing image prefix and regenerates the corresponding bad-sector map before appending anything. A previously failed sector that now reads successfully will also cause a mismatch. In that case start a new acquisition in a new directory.

Whole-disk identity checks include available identifiers such as a Linux NVMe namespace WWID or a Windows disk GUID or signature. An update that adds identifiers can reject a partial acquisition from an earlier build. Preserve the partial copy and start a fresh acquisition if the identity differs.

A cancellation takes effect between reads, after any blocked operating system call returns. A clean interruption leaves complete chunks for resumption. A crash or output failure can leave a torn write, an incomplete set of files or an extra temporary file. Inconsistent states are refused. Keep the partial files and start in a new directory if verification fails. On Windows, continuing an incomplete prefix requires enough extra room for a private copy of that prefix to prevent writes through hard links. Unix rejects multiply linked working files.

| File | Meaning |
| --- | --- |
| `acquisition.json` | Versioned source metadata, length in bytes and sector size used for resumption. |
| `image.dd` | Raw bytes, including any zero substitutions. Partial until verified. |
| `bad-sectors.jsonl` | One JSON object per zero substitution. `offset` is a zero-based byte position and `bytes` is the length. An empty file records no substitutions. |
| `report.json` | Published after a complete copy and readback. Contains `bytes`, `failed_sectors`, `sector_size`, `salvage`, `sha256` for the image and `map_sha256` for the map. |

Progress includes the rechecked prefix. After it reaches the source length, allow time to sync and read back both outputs. **Check for a successful exit and a report.** Any nonzero `failed_sectors` means source data was lost from this copy. Preserve the map. On systems with `sha256sum`, compare these hashes with the report later.

```sh
cd /mnt/recovery/session
sha256sum image.dd bad-sectors.jsonl
```

Readback checks that the saved bytes match what Rescue produced. It can be served from an OS cache. Metadata checks cannot establish a consistent snapshot of a changing disk, identify removable media uniquely or detect every source modification. The local files are unsigned. The digests cannot prove the original data was correct or reconstruct unreadable bytes.
