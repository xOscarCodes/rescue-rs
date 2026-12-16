# Recover files after a quick FAT format

A quick format can replace the root directory and allocation tables while leaving subdirectories and file contents in the data area. The unformat commands scan a regular image for these surviving directories. They leave the filesystem unchanged.

**Every result is an estimate.** Without the original allocation chain, the reader assumes the file occupied consecutive clusters. A fragmented file, reused space, a discard operation or a second format may give you unrelated bytes. Check the result against known content or an independent hash.

## List and recover

For a 64 MiB standalone image with 512-byte sectors, list candidate files first. Replace the example ID with the absolute directory entry ID from your listing and use a fresh output path on separate storage.

```sh
rescue unformat-list volume.img --offset 0 --length 67108864 --sector-size 512
rescue unformat-recover volume.img --offset 0 --length 67108864 --sector-size 512 --id 1050752 -o recovered.bin
```

The offset and exact volume length are in **bytes**. For a partition in a larger image, specify its byte offset and exclude any trailing partition padding. Logical sectors may be 512, 1024, 2048 or 4096 bytes. The range must be aligned and contain 24 through 4,294,967,295 sectors. Keep the source unchanged between the two commands.

The Rust APIs are `rescue::fatvol::unformat::list(image, base, length, sector, cancel, visit)` and `rescue::fatvol::unformat::recover(image, base, length, sector, id, destination, cancel)`. The listing includes an absolute short-record ID, display path, file size, absolute data offset, inferred cluster size and `estimated = true`. A name such as `/inode_4/Family history.bin` identifies the parent directory by its historical cluster number. Original ancestor names may be lost. Recovery rescans the image, finds the selected ID, writes only the declared length to a private temporary file and publishes without overwriting. It returns the SHA-256 digest of the recovered bytes.

## Evidence and limits

* A current FAT12, FAT16 or FAT32 boot record must match the selected volume. The scanner then considers only runs marked free in the enabled allocation tables, skipping disputed clusters. If no recognizable boot record remains, the scanner searches beyond the first sector without a current allocation check. Recognized competing formats and a plausible BPB with a missing signature are refused. For cases with intact allocation tables, see [FAT boot reconstruction](fat-rebuild.md) and [ordinary FAT recovery](fatvol.md).
* The scanner looks for sector-aligned `.` and `..` entries. At least two directories with distinct cluster numbers must agree on the same data start and cluster size. Multiple matching layouts stop the scan.
* Only the first cluster of each surviving directory is decoded. The reader handles VFAT names, with short-name fallback. It skips deleted records, empty files, out-of-range entries, estimated file runs overlapping each other and runs covering known directory clusters. Files in the lost root or later directory clusters need other recovery methods.
* A scan allows up to 1,048,576 free runs, 65,536 candidate directories, 256 MiB of directory data, 262,144 candidate files and 64 MiB of display names. Very large or heavily fragmented volumes may exceed these limits.

## Validation

The portable fixtures cover all supported sector sizes, embedded partitions, erased tables, overwritten space, overlapping candidates, ambiguous geometry, cancellation and output collisions. The optional native test formats temporary FAT12, FAT16 and FAT32 images with `mkfs.fat`, creates two directories with `mmd`, copies a file with `mcopy`, quick-formats again and compares the estimated export byte for byte. It also checks that new allocations suppress recovery.

```sh
cargo test --no-default-features --test fat_unformat
cargo test --no-default-features --test fat_unformat native_quick_format -- --ignored
```
