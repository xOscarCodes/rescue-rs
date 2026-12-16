# Embedded names and dates

`rescue::metadata::read(path, cancel)` reads a single regular file. It
rejects a final symlink, opens the file literally even for an E01 suffix,
and checks its size and available modification time again after reading.
It neither writes to the input nor consults neighboring files. A missing,
unsupported or malformed field generally yields `None`. I/O errors and
cancellation are errors. Keep the source directory stable during the read.

The result has five optional fields.

* `suggested_name` is a stem of up to 80 ASCII letters, digits and
  underscores. Other characters act as separators. Empty stems and
  Windows device names are discarded. The caller must handle duplicate
  stems, retain the verified suffix and create destinations exclusively.
* `date` retains the embedded wall time and its known UTC offset as an
  ISO 8601 string. `unix_seconds` is available only for UTC or an explicit
  offset. Do not apply the machine's current time zone to an unzoned date.
* `name_source` and `date_source` identify the selected fields. Camera
  clocks, archive members, PDF titles and other embedded fields can be
  wrong or deliberately misleading. A suggested name can reveal private
  information. Keep original recovery filenames and hashes for provenance.

## Supported layouts

| Format | Name | Time and limits |
| --- | --- | --- |
| JPEG and classic TIFF | ImageDescription | Prefer Exif DateTimeOriginal, then DateTimeDigitized, then TIFF DateTime. Match the corresponding OffsetTime tag only. Read the first 512 KiB and follow at most one Exif directory pointer. For JPEG, stay within the first Exif APP1 segment before the scan. |
| PNG | Uncompressed tEXt Title | UTC tIME. Check the CRC of each accepted metadata chunk. Inspect up to 4,096 chunk headers, 64 KiB of metadata and CRCs, and 4 KiB per text chunk. |
| PDF | Info Title | Prefer ModDate, then CreationDate with full date and time. Read the last MiB for a conventional trailer and flat, direct strings in a referenced Info dictionary of up to 16 KiB. Handles literal escapes, hexadecimal strings and UTF-16BE with BOM. Skips explicit encryption and does not decode object streams or XMP. |
| ZIP | First central directory entry's first component, omitting common package markers | Latest non-directory member time. Prefer the extended Unix timestamp when present on all files and in 1970 to January 2038. Otherwise report a DOS wall time, ignoring 1980-01-01 midnight. Single-disk classic ZIP, at most 8,192 entries and a 1 MiB directory. |
| RIFF WAVE, AVI, WebP | LIST INFO INAM | ICRD in YYYY-MM-DD HH:MM:SS format, without time zone. Read up to 4,096 top-level chunk headers and 64 KiB of lists. |
| gzip | FNAME | Nonzero UTC MTIME. First header within 64 KiB, including optional extra fields, comment and header CRC when present. |

The reader uses signatures and bounded metadata layouts, without decoding
media or verifying payloads. Only complete calendar dates and times to
whole seconds are considered. Unsupported encodings and unusual layouts
can yield no suggestion. No archive member is extracted.

## Development checks

Run `cargo test --test metadata` for the [synthetic regressions](../tests/metadata.rs).
Separate checks used Pillow JPEG, TIFF and PNG files, a ReportLab PDF
and Python gzip and ZIP output. The same six files were placed 64 KiB
apart in a 1 MiB raw image. PhotoRec at the [pinned revision](../NOTICE)
ran with `TZ=UTC` and `partition_none,blocksize,512,search`.

* PhotoRec appended `Sunrise_1` and `Summer_report` to the PDF and ZIP
  recovery names. The reader suggested those same stems. It also obtained
  names from PNG Title and TIFF ImageDescription tags.
* PhotoRec set the JPEG timestamp to 2023-04-13 00:30:04 UTC. The camera
  recorded 00:30:04 with offset −05:00. The reader retained that offset
  and returned 05:30:04 UTC. It retained TIFF and ZIP local clock values
  without assigning them a UTC timestamp.
* PhotoRec did not recover the 36-byte gzip sample in that scan. The
  reader obtained its name and Unix time from the original regular file.

These observations compare metadata decisions for that sample. They do
not measure recovery rates or imply that an embedded title was an
original filesystem filename.
