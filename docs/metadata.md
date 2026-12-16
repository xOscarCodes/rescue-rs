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
| JPEG, classic TIFF, Olympus IIRO, Panasonic RW2 and WDP | ImageDescription | Prefer Exif DateTimeOriginal, then DateTimeDigitized, then TIFF DateTime. Match the corresponding OffsetTime tag only. Read the first 512 KiB and follow at most one Exif directory pointer. For JPEG, stay within the first Exif APP1 segment before the scan. |
| PNG | Uncompressed tEXt Title | UTC tIME. Check the CRC of each accepted metadata chunk. Inspect up to 4,096 chunk headers, 64 KiB of metadata and CRCs, and 4 KiB per text chunk. |
| PDF | Info Title | Prefer ModDate, then CreationDate with full date and time. Read the last MiB for a conventional trailer and flat, direct strings in a referenced Info dictionary of up to 16 KiB. Handles literal escapes, hexadecimal strings and UTF-16BE with BOM. Skips explicit encryption and does not decode object streams or XMP. |
| ZIP | First central directory entry's first component, omitting common package markers | Latest non-directory member time. Prefer the extended Unix timestamp when present on all files and in 1970 to January 2038. Otherwise report a DOS wall time, ignoring 1980-01-01 midnight. Single-disk classic ZIP, at most 8,192 entries and a 1 MiB directory. |
| RIFF WAVE, AVI, WebP | LIST INFO INAM | ICRD in YYYY-MM-DD HH:MM:SS format, without time zone. Read up to 4,096 top-level chunk headers and 64 KiB of lists. |
| gzip | FNAME | Nonzero UTC MTIME. First header within 64 KiB, including optional extra fields, comment and header CRC when present. |

### Additional PhotoRec fields

The [header readers](../src/metadata/callbacks.rs) inspect up to 4 KiB
unless a row below specifies a larger limit. They never use the input
filename as evidence. A number such as `record_79` is a reference from a
filesystem header. The original filename may be unrelated.

| Format | Name | Time and limits |
| --- | --- | --- |
| PE executable or DLL | OriginalFilename stem, then InternalName | COFF TimeDateStamp, excluding zero and all ones. Reproducible builds may store a hash here. Read the first 64 KiB and one .rsrc section up to 1 MiB. Follow three numeric version directory levels and read the first language and translation with StringFileInfo first. |
| ASF | — | Creation FILETIME in the File Properties object of a complete header within 64 KiB. |
| Windows Registry and Prefetch | Prefetch executable from an uncompressed SCCA header | Registry regf modification FILETIME. |
| Unix ARJ and LZH | Level 0 LZH first filename up to the first dot | Latest ARJ creation or modification time for Unix host headers. Verify the ARJ basic header CRC and LZH header checksum. |
| QCOW v1, systemd journal, dump, PYC | — | QCOW mtime, first journal entry realtime, little-endian tape date or legacy CPython source mtime through 3.2. |
| DDF, DPX, DSS and DS2 | — | DDF v3–5 master date, DPX v1.0 creation or speech recording creation with two-digit years interpreted as 1980–2079. |
| SP3, Steuer, FITS | — | SP3 examination time, Steuer English month timestamp or quoted CREA_DAT in the primary FITS header ending within 64 KiB. |
| iCalendar | — | First complete DTSTART within 64 KiB. Only an explicit Z yields a UTC value. No time zone database lookup or line unfolding. |
| FAT directory, ext directory or superblock, NTFS MFT | Cluster, inode, superblock block number or MFT record number | FAT dot entry modification wall time. These hints apply to individual structures and do not enumerate a filesystem. |
| MPEG transport streams, QuickTime, R3D | First PID from 188- or 192-byte packets, first selected QuickTime atom type, or RED1 R1 clip stem | — |
| D2S, EXS, NDS, PZH, RPM | Character, instrument, title, PZH header name or RPM lead name | — |
| PAR2, QuickBooks, Terraria | First PAR2 FileDesc name, backup title or world name | PAR2 packets and Terraria pointers must fit the first 64 KiB. Only one-byte world name lengths. |
| HTML, flat OpenDocument, GETRS XML | Simple HTML title before the body, office:meta dc:title or UTF-16LE filename | No scripts or external entities are evaluated. |

New binary epoch readers accept positive seconds through 2106-02-07
06:28:15 UTC and drop fractions. Other new clocks without zone information
retain local calendar values. Remaining differences from the
[callback inventory](parity.md#source-inventory) include Palm application
dates with ambiguous epoch and field layout, compound document titles
and Magic Lantern split-file suffix changes. The metadata API cannot
change a recovered extension.

The reader uses signatures and bounded metadata layouts, without decoding
media or verifying payloads. Only complete calendar dates and times to
whole seconds are considered. Unsupported encodings and unusual layouts
can yield no suggestion. No archive member is extracted.

## Development checks

Run the [original regressions](../tests/metadata.rs) and
[header cases](../tests/metadata_callbacks.rs) with the first command.
The second command needs the pinned upstream programs and runs them in
temporary directories with a UTC environment.

```sh
cargo test --locked --test metadata --test metadata_callbacks
REFERENCE_BIN=/path/to/testdisk/src cargo test --locked --test metadata_callbacks -- --ignored
```

On 20 new timestamp fixtures, 17 matched the calendar fields reported by
`fidentify /time`. The comparison checks three special cases separately.

* FITS loses the primary date when the upstream header check resets recovery state.
* SP3 subtracts one from the day upstream. Rescue keeps the encoded day.
* Steuer uses an uninitialized daylight-saving flag upstream and reported
  one hour earlier in the comparison. The test accepts either value from C
  and requires the written clock from Rust.

The name comparison places 22 synthetic samples 128 KiB apart in one image
and enables TS. PhotoRec recovered 18. Seventeen matched the suggested
stem directly. For the PE sample it appended `Player_exe` without a suffix.
Rust suggests `Player` and leaves the suffix to the caller. The other four
cases exercise FAT, MFT and two ext structures marked `recover=0` in C.
Offline tests check their suggested names. These are header fixtures,
without a guarantee of usable file contents.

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
