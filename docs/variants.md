# Additional PhotoRec variants

Use `--extended` and the existing family filter to include these signatures.
For example, the `pst` filter includes Windows Address Book files. A recovered
file can have a different extension from its filter.

| Filter | Recovered format | How the probe finds the end |
| --- | --- | --- |
| `dat` | Glavna Knjiga and BrowserVisit history | Estimate up to 2 MiB. Both history layouts require `BrowserVisit` 44 bytes after the start of `NFPKDDAT`. |
| `drw` | Designer drawing | Estimate from the ten-byte Designer signature. PhotoRec calls this handler `drw2` and writes `.drw`. |
| `pst` | Windows Address Book (`.wab`) | Estimate from the 16-byte identifier. |
| `mb` | Maya Personal Learning Edition (`.mp`) | Estimate after checking `FOR4` and `MPLEFOR4`. |
| `qbb` | Sybase QuickBooks (`.qbw`) | Estimate after checking the marker at byte 20 and `Sybase` at byte 2170. |
| `riff` | After Effects project (`.aep`) | Big-endian RIFX length plus eight bytes, with form type `Egg!`. |
| `mp4` | QuickTime without an initial file type box, prefixed ISO media, JPEG 2000 | Follow complete boxes using their 32-bit or extended 64-bit lengths. |
| `png` | JNG and MNG | Check each chunk CRC through IEND or MEND respectively. |
| `pnm` | Plain PBM, PGM and PPM | Read the declared number of ASCII samples and one final separator, including paired CRLF. |
| `pcx` | Uncompressed or legacy RLE PCX | Check geometry, planes, row stride and the optional 256-color palette. |
| `zip` | WinZip with a `PK00` marker | Validate the ZIP directory and local records. All offsets must use the same origin, either at the marker or at the first local header. |
| `ogg` | Single-page Ogg stream | Verify the page CRC and both stream boundary flags. |
| `mpg` | MPEG system header and MPEG-4 Visual | Follow system packets, or require a visual object layer, picture and sequence end code. |
| `m2ts`, `ts` | MPEG transport streams | Count complete packets at 188- or 192-byte intervals. Check stream identifiers for `.m2t`, `.m2ts` and `.tod`. |

The existing IE history, Pro/ENGINEER, PST/DBX, Maya and QuickBooks probes
remain active. In particular, the earlier QuickBooks layout requires both
the little-endian value 86 at offset 4 and `MAUI` at offset 96. The scanner
uses the latter as its anchor. The length comes from the block count.

## Limits

Estimated recoveries stop at the next accepted file or a cap of 16 MiB,
subject to the smaller DAT limit and the requested scan bounds. They can
include unrelated bytes. A valid container boundary or checksum does not
guarantee the contents will open.

* The single-byte PCX and TS triggers apply at 512-byte boundaries relative
  to the scan start. Transport recovery requires at least five consecutive
  packets and a non-null payload. More specific primary registrations take
  priority at the same offset.
* QuickTime searches the first 64 KiB for an identifying atom. Padding alone
  is insufficient. The atom walker can recover a standalone media-data atom
  even if its movie metadata is missing. Zero-sized boxes cannot establish
  an end on a raw disk image.
* Plain Netpbm uses PhotoRec's comment-prefixed triggers and reads up to
  256 MiB after the two-byte type. The MPEG-4 Visual scan requires a layer
  within the initial 64 KiB search and a sequence end within 512 MiB.
* WinZip uses the classic single-volume ZIP validator. Spanned archives
  and ZIP64 offsets are outside this handler.

Run `cargo test --lib --no-default-features variants::` for in-memory
fixtures covering primary dispatch isolation, short reads, invalid records,
boundary markers, checksums and cancellation.
