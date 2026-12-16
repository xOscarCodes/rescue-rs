# Structural checks for image and camera file ends

An extended scan can promote selected estimates to structural findings.
For example, run `rescue scan disk.img --extended --formats xcf,x3f,nd2,pct`.
These additional readers operate after the initial header check. If the
objects below are absent, inconsistent, outside the scan range or beyond
the reader's local limits, the original estimate can still be reported.
Cancellation and underlying read errors propagate. The scanner's shared
read budget and maximum file size apply throughout.

## Image documents and microscopy

* **XCF** walks GIMP's sequential layout through version 17. It checks
  properties, layer and channel lists, masks, hierarchy dimensions, sample
  width, tile pointers and dummy levels. Offsets widen at version 11.
  The last tile ends after its uncompressed pixels, the last complete RLE
  byte plane, or a finished zlib stream with the expected output size.
  Limits include 1 GiB of input, 512 MiB of decoded tile data, 16,384
  layer and channel entries, and one million properties and tiles combined.
  Reordered objects, nonempty effect lists and newer path layouts can
  fall back to estimates. See the [GIMP XCF specification](https://github.com/GNOME/gimp/blob/GIMP_2_10_36/devel-docs/xcf.txt)
  and [GIMP's writer](https://github.com/GNOME/gimp/blob/master/app/xcf/xcf-save.c).
* **PICT** follows word-aligned QuickDraw v2 opcodes when the 16-bit size
  did not establish a boundary. It requires drawing content and an EndPic
  opcode at a record boundary. It supports common vector and text operations,
  regions, comments, sized QuickTime records, bitmaps, indexed PixMaps and
  selected 32-bit direct PixMaps. It verifies PackBits row output sizes.
  Unsupported operations stop the check. Limits are one million operations,
  one million raster rows and 1 GiB. See [ImageMagick's PICT reader](https://github.com/ImageMagick/ImageMagick/blob/main/coders/pict.c).
* **X3F** versions 2 and 3 require a version 2 SECd directory and a final
  back-pointer to its exact position. Up to 64 nonoverlapping IMAG, IMA2,
  PROP and CAMF entries must match their section signatures, including
  at least one image with dimensions. The search covers 256 MiB.
  See [ExifTool's Sigma reader](https://github.com/exiftool/exiftool/blob/master/lib/Image/ExifTool/SigmaRaw.pm).
* **ND2** versions 2 and 3 require a signature chunk, a file map and a
  40-byte footer pointing back to the map. Entry names, offsets and data
  lengths must match nonoverlapping chunks including image data. The reader
  also handles a duplicate footer inside the map followed by zero padding.
  The search covers 1 GiB with an 8 MiB map limit and at most 131,072 entries.
  Both directory searches inspect at most 64 candidate markers.
  See [nd2's chunk reader](https://github.com/tlambert03/nd2/blob/main/src/nd2/_parse/_chunk_decode.py).

## Narrow camera layouts

These three paths have **synthetic test coverage only**. Real cameras can
use different packing, indexes or private trailing data. Check the result
with a suitable decoder before relying on it.

* **ORF and RW2** require a single directory with simple metadata preceding
  one full-height strip. An explicit location and encoded byte count must
  agree with the geometry. The ORF path is for uncompressed IIRS samples at
  10, 12, 14 or 16 bits. The RW2 path checks Panasonic RAW 1 at 12 bits
  with complete groups of 14 samples in 16 bytes. It declines separate
  RawDataOffset references, decoded byte counts and additional directories.
  See [Panasonic RAW tags](https://github.com/exiftool/exiftool/blob/master/lib/Image/ExifTool/PanasonicRaw.pm)
  and [LibRaw's Panasonic layout check](https://github.com/LibRaw/LibRaw/blob/master/src/metadata/identify.cpp).
* **R3D** can qualify a RED2 candidate only when it also contains the
  conventional RED atom layout. Every REDV offset must match the RDVO
  index and the 56-byte REOB, REOF or REOS trailer must agree on the
  index location and video count. The limit is one million atoms and
  32-bit positions. [FFmpeg's RED reader](https://github.com/FFmpeg/FFmpeg/blob/master/libavformat/r3d.c)
  describes the index and trailer for RED1. Compatibility with camera
  RED2 variants is unverified.

Contax RAW, ARRI and Sigma X3I remain estimates. Dimensions or embedded
pictures alone do not determine the enclosing file's length.

## Packed raster layouts

- `xv` checks the P7 332 header, comment lines, two positive dimensions and the 255 palette limit. It reads a single byte per pixel. The test image also opened in Pillow's XV thumbnail reader.
- `qkt` checks QuickTake 100 geometry at byte 544 for 640 × 480 or 320 × 240 frames, including rotated frames. The two sample encodings average three bits per pixel. The supported payload starts at 736 or 738. QuickTake 150 uses a different encoding.
- `rdc` checks the Rollei text header through `EOHD`. A two-byte-per-pixel thumbnail at the declared offset precedes a raw raster with ten bytes per eight photosites. Only sensor widths 1,316 and 2,568 are recognized.

The camera checks follow the geometry and bit widths in [dcraw](https://github.com/ncruces/dcraw/blob/master/dcraw.c). QuickTake and Rollei fixtures are synthetic. Extra camera-specific data after the raster may be omitted.

## Verification

Run `cargo test --locked --lib boundaries::images` for portable fixtures.
An additional local check exercised five samples with 31 leading bytes
and 79 trailing bytes. Each reader returned the original file length and
declined the sample with its last byte removed.

| Sample | Bytes |
| --- | ---: |
| GIMP 3.0.4, two RGBA layers, 16 × 16 | 1,533 |
| GIMP 3.0.4, two RGBA layers, 135 × 105 | 1,855 |
| ImageMagick 7.1.1-43, 128 × 16 gradient PICT | 764 |
| [nd2 microscopy test file](https://github.com/tlambert03/nd2/releases/download/test-data/dims_t3c2y32x32.nd2) | 352,256 |
| [ExifTool Sigma.x3f fixture](https://github.com/exiftool/exiftool/blob/master/t/images/Sigma.x3f) with dummy image payloads | 1,464 |

The checks establish structural extents. They do not authenticate content,
decode camera images or test the entire scan pipeline.
