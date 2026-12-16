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
- `--formats` filters by family. Identification also accepts `tga` for TGA
  2.0 files with a validated footer directly after the pixels. This covers
  unpaletted 8-bit grayscale and 24/32-bit true color, raw or run-length
  encoded. Packets must stay within rows, with at most one million packets.
  Color maps, interleaving, extension areas and developer directories are
  unsupported. TGA lacks a reliable leading signature for scanning a disk.

The library entry point is `rescue::identify(path, &options, &cancel)`.
It returns `io::Result<Option<Identification>>`. An unknown file returns
`Ok(None)`. Input errors, cancellation and invalid selectors return errors.
Only `formats`, `extended`, `signature_file`, `partial` and `max_file_size`
apply. Identification creates no recovery directory and makes no changes
to the input.
