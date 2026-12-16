# Media and legacy documents

Select a family by the key in the first column, for example `rescue scan disk.img --formats mp3,mkv,doc`. Results use the detected subtype where possible. These probes check contiguous file structures. A structural result can still contain damaged or undecodable content.

| Family keys | Boundary checks and coverage |
| --- | --- |
| `mp3`, `aac` | MPEG-1, 2 and 2.5 Layer III frames, including variable bit rates, or ADTS AAC frames. Requires three compatible frames, or two with an ID3v2 prefix for MP3. For [free-format MP3](codecs.md), three matching headers establish the frame spacing. Can include a trailing APEv2 header and footer or ID3v1 tag. |
| `flac` | Native FLAC with a known or zero STREAMINFO sample count. Unknown-length streams stop at the last complete CRC-checked frame before EOF or non-sync bytes, so sync damage can shorten a recovery. Checks metadata lengths, frame headers, subframe and residual layouts, CRC-8 and CRC-16. Does not decode audio or verify the PCM MD5. |
| `amr`, `caf`, `ape`, `wv` | Good AMR or AMR-WB speech frames, CAF with a sized data chunk, Monkey's Audio versions 3.98–5.00, WavPack with a known 32-bit sample count. |
| `asf`, `mkv` | ASF file properties, stream types and data object yield ASF, WMA or WMV. EBML document type and a sized segment containing Info, Tracks and Cluster yield MKV or WebM. The [streamed reader](codecs.md) handles unknown-size Segments and Clusters. |
| `mpg`, `ts`, `m2ts` | MPEG program streams and elementary video with a sequence end. For transport streams the first recovered packet must begin a PAT or SDT. Requires a PAT, payload and at least five consecutive 188-byte or timestamped 192-byte packets. Earlier packets can be omitted. |
| `flv`, `swf`, `rm` | FLV tag sizes and back pointers, SWF lengths and RealMedia packet sizes. CWS uses a zlib stream with a 256 MiB decompressed limit. ZWS uses its length and LZMA properties without decompressing. |
| `doc` | OLE compound files v3 and v4. Checks DIFAT, FAT, mini-FAT and directory chains. Stream names suggest DOC, XLS, PPT, VSD, MSG or StarOffice types. Other files use OLE. Output ends at the highest allocated sector. Each allocation table is capped at 4,194,304 entries. |
| `rtf`, `djv` | Balanced RTF groups with escapes and binary fields up to 128 MiB, or DjVu FORM chunks. RTF ends on the closing brace. |
| `jp2`, `icns`, `exr` | Sized JP2 boxes and codestream markers, Apple icon chunks, single-part non-deep OpenEXR scanlines and single-level, mipmap and ripmap tiles. |
| `pnm`, `psb`, `pcx` | Binary PBM, PGM and PPM with a header up to 4 KiB, raw or RLE Photoshop large documents, RLE PCX scans with optional palette. |
| `dpx`, `raf` | DPX file and image-element headers, Fujifilm raw images through the declared preview and sensor data ranges. Ancillary bytes after the last declared extent can be omitted. |

Frame-based formats without a file length can end at an interrupted run. Adjacent compatible streams may merge. Embedded scans can also find later frames of a stream. Scan and probe budgets still apply. Check recovered content in a safe viewer before relying on it.

Run `cargo test --test media` for portable structural fixtures, including cross-chunk starts, trailing bytes, invalid fields, damaged checksums and cyclic chains. These tests require no external encoders.
