# Checking the 21 header disagreements with nonempty inputs

The [0.4.0 comparison](https://github.com/xOscarCodes/rescue-rs/blob/v0.4.0/docs/comparison.md) reported 21 registrations where
`fidentify +HINT --check` labeled a zero-filled 64 KiB probe and a selected
Rescue scan found nothing at offset zero. A signature alone can satisfy a C
header callback even when it provides no information about the file end.
In 0.5.0 both QuarkXPress probes also match. The [other 19](carving-comparison.md#differences) still differ on the sparse probes.

[The focused test](../tests/variant_checks.py) generates **24 nonempty
fixtures for those 21 registrations**. Against the pinned 7.3-WIP build at
`1656893508ab347212b9694e3fef40e6c26c3be4`, all 24 matched the expected
extension in both tools. Rescue also recovered exactly one file at offset
zero with identical bytes in every case. Each input was isolated and the
Rescue run used `--extended --formats KEY`. This compares labels with
`fidentify` and bytes with the generated originals. The [whole-image
comparison](comparison.md) separately tests PhotoRec carving.

| Registration indices | Generated input | Boundary evidence in Rescue |
| --- | --- | --- |
| 56 | CHE records | Record lengths through `ConnectionInfo` |
| 132 | Three tiled OpenEXR images | Offset table, chunk coordinates and lengths for one level, a mipmap rounded up and a ripmap rounded down |
| 140 | FBX 7400 and 7500 | 32-bit and 64-bit node offsets, null record and final binary marker |
| 144, 331 | FDS and iNES images | One 65,500-byte side or explicit program and character ROM sizes |
| 150, 151 | FLAC from a pipe, with and without metadata after STREAMINFO | Frame numbering, structure, CRC-8 and CRC-16 even when the sample count is unknown |
| 256, 268 | Two lzip members and a stored lzop block | Member-relative size trailers or header checksum and block lengths |
| 336 | Theora video with Vorbis audio | Per-stream page sequences, packet continuations, page CRCs and both end flags. The Theora identification packet selects `.ogv`. |
| 344, 345 | Little-endian PCAP with shortened packets | Pre-2.3 original-length-first layout and 2.4 captured-length-first layout. Both orders are recognized for 2.3. |
| 355 | Python binary plist | Offset table, root offset and trailer |
| 403, 404 | Intel and Mac QuarkXPress headers | Estimated `.qxp` from the full eight-byte header. Its `XPR3` suffix no longer cuts the estimate at byte four. |
| 453, 454 | POSIX and GNU tar | Header checksums, octal or positive base-256 sizes and two zero blocks |
| 538, 557, 562 | HTML, UTF-16LE XML and MOL2 | Closing HTML tag, parsed XML root and an estimated contiguous text span for MOL2 |
| 733 | Vault container | NUL-terminated identifier pattern |

The two QuarkXPress probes now retain the estimated label. **The other 19
zero-filled probes remain rejected**. For example, an empty side count,
a zero snapshot length or missing FLAC frames cannot establish the respective
boundaries. The tests include synthetic containers and record layouts.
Program data, proprietary application payloads and encrypted content were
not validated by their original applications. FFmpeg decodes the generated
audio, video and EXR fixtures.

## Limits

* OpenEXR supports non-deep, single-part scanline or tiled images with at
  most 1,048,576 contiguous chunks. Compressed pixel data is not decoded.
* With no declared FLAC sample count, the last validated frame before EOF or
  non-sync bytes ends the result. A damaged sync can shorten such a stream.
  A detected sync still requires a complete, valid frame.
* Ogg tracks at most 1,024 logical streams and one million pages. After
  the last active stream ends, a new beginning starts a separate file.
  A missing end page or invalid CRC prevents a complete result.
* The lzip walk examines up to 256 MiB and checks member sizing without
  decompressing data or verifying payload CRCs. Adjacent valid members can
  be indistinguishable from separate files. If no trailer is found, the
  preexisting estimated result remains available.
* A standalone input cannot demonstrate estimate accuracy on a disk.
  The Rust tests add trailing bytes, split headers and malformed fields.

## Reproduce

Use Python 3.10 or later, FFmpeg with libtheora and libvorbis, and
`fidentify` built from the [pinned source](../NOTICE). Run from the source
root, substituting your actual binary paths.

```sh
cargo build --locked
python3 tests/variant_checks.py target/debug/rescue /path/to/fidentify
cargo test --locked --lib --test media --test estimates --test fragments --test translated --test robustness
```

The script prints registration index, generated length, checked C label and
the Rust list of offsets, sizes and labels. It exits unsuccessfully on a
mismatch, including a difference in any saved byte.
