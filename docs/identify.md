# Identify one file

Use `identify` to check a recovered file's type and the length its parser can
account for. It reads a single regular file from byte zero. The filename does
not influence type detection. Even an E01 file is read literally, without
decoding the image or joining adjacent segments. Use `scan` to search inside
an image or look for objects at other starting offsets.

```sh
rescue identify recovered.bin
rescue --json identify recovered.bin --extended
rescue identify audio.dat --formats riff,mp4
rescue identify unknown.bin --signature-file local.sig
```

A match reports the selector (`family`), the detected subtype (`extension`),
the recognized length in bytes (`size`), the full input length (`file_size`)
and an `integrity` level. For example, a WAV file can have family `riff` and
extension `wav`. JSON output for an unrecognized file is `null`.

- `checksum` means the parser checked supported checksums. `structural`
  means the parser accepted the layout. Neither guarantees that a viewer
  can open the entire file.
- `--extended` enables additional formats, including estimated matches.
  A [custom signature](guide.md) can also produce an estimate. The length
  of an estimate can simply reflect the available bytes.
- `--partial` allows tentative results when a matching parser runs out of
  data. A `--max-file-size` limit below the actual length can cause this.
  A shorter detected span can also mean padding, a second file or an
  unsupported part of the format.
- `--formats` filters by family. Identification includes [TGA](#tga-images)
  by default. Disk scans require `--extended` for this format.

The library entry point is `rescue::identify(path, &options, &cancel)`.
It returns `io::Result<Option<Identification>>`. An unknown file returns
`Ok(None)`. Input errors, cancellation and invalid selectors return errors.
Only `formats`, `extended`, `signature_file`, `partial` and `max_file_size`
apply. Identification creates no recovery directory and makes no changes
to the input.

## Use fidentify syntax

See the [plain header comparison](identify-raw.md) and [checked results](comparison.md#checked-fidentify-labels) for the differences between identifying and recovering a file.

```sh
rescue fidentify --check --time first.jpg second.zip recovered/
rescue fidentify /check +gif +ctg folder/
rescue --json fidentify +mov +png -- ./+sample
```

Use up to 515 explicit file or directory arguments. The CLI accepts `/check`,
`-check` and `--check`, and the corresponding forms of `--time`. Use `--`
before paths that could be mistaken for selectors or options. Each `+HINT`
uses the case-sensitive upstream spelling. For example `+DB` enables the
signature at byte zero, while `+db` checks Berkeley DB at byte 12.
`--hints gif,ctg` is equivalent to `+gif +ctg`. Omitting selectors enables
the full built-in identification catalog. Unknown selectors fail before
opening inputs. An empty command line never starts a directory scan.

The same API is available through `rescue::IdentifyRequest::run` and MCP.
Call `rescue_fidentify` with arguments such as
`{"inputs":["@output/photos","cover.bin"],"hints":["jpg","png"],"time":true,"check":true}`.
Each output record has a zero-based input number, a relative path and an
`identification` object or null. Use the input number to distinguish
identical names from separate trees. The file count limit covers all
arguments together. Directory link handling matches `identify-tree`.

Validation remains enabled. `--check` also shows the measured size for a
recognized structural or checksum boundary. The [camera and filesystem
checks](identify-only.md) can report a header without assigning a file end.
Such a label has no integrity rating. No additional file type is enabled
for carving by this command.

With all selectors enabled, the upstream Dovecot header can win before a
signature at a later offset. Its first 48 bytes are all zero. Without checks
this label gives little evidence. With `--check` or `--time` the Dovecot
reader requires the full zero run and two following bytes. On failure it
reports unknown. Select a single family explicitly to test a later-offset
header, or use `identify` to keep looking for other validated layouts.

`--time` reads [embedded dates](metadata.md) using the same open file
as identification. It preserves the recorded zone, uses `Z` for UTC and
leaves unzoned dates unzoned. Upstream formats many dates in the host zone.
Output sizes, time fields and accepted variants can differ.

## Identify a directory

`rescue --json identify-tree recovered/ --extended` visits ordinary files recursively and emits a JSON object per file. The `path` field is relative to the selected folder. `identification` is null when no selected reader accepts the file. The catalog is compiled once for the traversal. The command skips links, Windows reparse points and non-regular files. It stops with an error if a directory would exceed 64 levels, a read fails or the next file exceeds the count limit (`--max-files`, default 100000).

The order is the host filesystem's enumeration order. The Rust library visitor receives relative paths as `&Path`. JSON display names can be lossy for non-UTF-8 filenames. Use the original host paths for file operations. For MCP, use `rescue_identify_tree` with `dir`, such as `@output/photos`.

## TGA images

```sh
rescue identify recovered.bin --formats tga
rescue scan disk.img --extended --formats tga
```

TGA has no unique starting signature. When scanning an image, Rescue
only checks starts on 512-byte boundaries relative to the selected range.
Identification checks byte zero. Both modes match the image type and
empty color map fields at bytes 1 through 7, then require nonzero
dimensions and a supported pixel layout.

The reader supports TGA 2.0 unpaletted 8-bit grayscale and 24/32-bit
true color, raw or run-length encoded. An optional image ID can precede
the pixels. Packets must stay within rows, with at most one million
packets. The complete footer must immediately follow the raster, even
with `--partial`. Color maps, interleaving, extension areas and developer
directories are unsupported.
