# Use embedded names and dates on a separate copy

After a successful carve, inspect individual files with `metadata` or create a second collection with `organize`. Keep enough free space for the entire second collection and a temporary copy of the manifest.

```sh
rescue metadata recovered/f0000000000100000.jpg
rescue organize recovered --restore-times -o named
rescue verify named
rescue dfxml named -o named.xml
```

The original run stays unchanged. Rescue verifies the source manifest and completion summary before creating the destination. It checks the SHA-256 digest of each new copy against the checked row before publishing the file. A cancelled or failed operation can leave a partial collection without a completion summary.

See [supported metadata and parser limits](metadata.md). When available, the prefix combines a compact date, a portable title or both. The original offset-based name stays intact after a double underscore. For example, an embedded PDF title can produce `20220101120000_Field_Notes__f0000000000100000.pdf`. The original suffixes still indicate estimates, partial files or fragmentation. Duplicate titles cannot overwrite other results. Files without usable hints keep their existing name.

The extended manifest records `metadata`, its source fields and `time_set`. Without `--restore-times`, no file modification time is set from its contents. With the flag, only an explicit UTC instant or a date with a time zone is eligible. A local date without an offset can contribute to the name. Unsupported dates or host timestamp errors count as unavailable. Embedded clocks may be incorrect. File verification covers bytes and file names, not the truth of title or time metadata.

Use a private destination outside the original recovery. This command accepts completed, unmodified carving runs. Filesystem trees already preserve names in their own manifest. They use a separate copy format.
