# TestDisk partition logs and volume headers

Use a stable raw image or a supported EWF set. Supply the original logical sector size in bytes. The default is 512. Use a fresh path on separate storage for each export. Both writers return the SHA-256 of the saved file.

## Save and inspect partition candidates

```sh
rescue save-backup disk.img --sector-size 512 -o backup.log
rescue backup-index --backup backup.log
rescue load-backup disk.img --backup backup.log --entry 1 --sector-size 512
```

`save-backup` writes one TestDisk text set from the current partition table. It records a Unix timestamp, a disk description and partition rows. Both start and size are **logical sectors** in the text file. The description from this writer includes the sector size and omits the source path. Original TestDisk logs may lack a reliable sector-size field. Verify that the supplied sector size and disk match the saved layout.

`backup-index` lists all sets in file order, starting at 1. The row count includes extended containers and links. Choose the intended set by its timestamp and disk description.

`load-backup` reads that set, validates its ranges against the image and combines its data partitions with the current table for inspection. **Loading never writes a partition table.** The reported scheme comes from the current image. Offsets and sizes in the result are absolute bytes and byte counts. The reader probes the image again for filesystem signatures and labels. Identical ranges appear once with their sources. Conflicting types and overlapping ranges produce warnings. A saved range may refer to an earlier layout or a different device.

| Status | Meaning |
| --- | --- |
| `P` or `*` | Primary or bootable primary partition |
| `L` | Logical partition |
| `D` | Deleted or proposed entry, retained as a candidate |
| `E` or `X` | Extended container or EBR link, retained in the log and omitted from the merged data volumes |

Check the ranges against `rescue inspect disk.img --deep` before choosing a volume. The log cannot reproduce boot code, GPT GUIDs, labels or partition attributes. It has no authentication or content checksum. Keep an independent image backup.

## Save binary headers

```sh
rescue save-headers disk.img --sector-size 512 -o header.log
```

`header.log` is a separate binary format. Each record contains a 512-byte padded description followed by 131,072 bytes from the start of a data partition. The cylinder, head and sector fields use a synthetic geometry of 255 heads and 63 sectors per track. A partition shorter than the requested payload aborts the entire export. Container and link rows are skipped.

**Protect this file as sensitive data.** It contains real image bytes that may include filesystem metadata, encryption headers and file contents. It cannot be loaded with `load-backup`.

## Compatibility and limits

- The library entry points are `disk::save_backup`, `disk::backup_index`, `disk::load_backup` and `disk::save_headers`. Each writer creates a new file. Existing destinations are preserved.
- New text files must fit TestDisk's 5,120-byte input buffer including its terminating NUL. Each decimal sector field must fit ten digits. Order numbers above 99 become zero. GPT uses `Id=00`, following TestDisk. Legacy labels use available one-byte type codes and can have synthetic ordering. A disagreement between two valid GPTs or an inconsistent MBR prevents export.
- Input can contain multiple appended sets, LF or CRLF endings, and descriptions in a local encoding. Display strings replace undecodable or unsafe characters. The reader checks the entire log and rejects malformed rows. Limits are 8 MiB, 4,096 bytes per line, 4,096 sets, 4,096 rows per set, 65,536 rows total and 4,096 combined partition candidates.
- Run `cargo test --no-default-features --test backup --test disk --test legacy` for generated fixtures. A separate comparison with TestDisk 7.3-WIP on an 8 MiB MBR image with two logical partitions matched all five partition rows and all three header geometry lines and binary payloads. Both TestDisk's C loader and the Rust loader read the two text exports. The disk image hash stayed unchanged.
