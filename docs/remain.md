# Specialist PhotoRec formats

These 27 probes run after the scanner matches the registered magic bytes. They read from a bounded view of the source. An extent describes the bytes to copy. It does not imply that every frame is playable or that an encrypted file can be opened.

## Boundary checks

| Keys | Method |
| --- | --- |
| bvr, dad, idx | Walk Blue Iris, DHAV or RT60 records. A zero-length BLUE payload includes its terminal header. |
| dv | Follow 120,000-byte NTSC or 144,000-byte PAL frames and check the DIF block IDs of the final two whole frames. |
| mlv, r3d | Read Magic Lantern block lengths and split-file numbers, or RED1 atom lengths through the REO trailer. A split MLV header with unknown part count can yield an extension such as m01. RED2 remains an estimate. |
| mdat, mxf | Follow QuickTime atoms starting at mdat (output mov), or MXF BER lengths and the footer partition pointer. A standalone media payload may lack playback metadata. |
| fits | Count 80-byte cards through END, apply BITPIX, axis lengths and group counts, round headers and data independently to 2,880 bytes, and include XTENSION units. Verify supplied DATASUM and CHECKSUM fields. Report checksum integrity only when every unit has a valid CHECKSUM. |
| hdf, pdb | Walk forward HDF4 descriptor tables, including the trailing zero used by HDF4 writers when present. For PDB, check the date layout and fixed-width lines with consistent LF or CRLF endings. |
| che, indd, nk2, snag | Follow embroidery blocks through ConnectionInfo, InDesign master pages and contiguous object markers, Outlook property lists, or an embedded compound file at byte 24. |
| crw, orf, rw2 | Require Canon HEAPCCDR plus a final CIFF directory matching its own offset and record count. Walk little-endian image directories and strip, tile and JPEG size pairs for IIRO and RW2. Panasonic private image data may extend past those tables. |
| fh5 | At the declared AGD1 data end, check the object dictionary and every entry in the following record list. A complete index gives a structural end. |
| pct | Validate PICT rectangles and look for an EndPic opcode at candidate lengths, allowing a wrapped 16-bit size with or without the 512-byte prefix. |
| mig, spf, tib, vault | Follow Windows migration streams, look for the ShadowProtect terminal sector, check the reversed Acronis v2 signature at a sector end, or match the SafeBoot trailer pattern across read boundaries. |

## Estimates and limits

* Dovecot requires 80 KiB of zeros followed by two bytes that are not both zero. This pattern can occur in unrelated data. When the FreeHand 5 index cannot be validated, the estimate allows up to 4 KiB after the declared size. FileMaker checks the secondary HBAM marker and rounds down to a whole page, with fmp12 for Pro 12. Opera preferences stop at invalid UTF-8 or a disallowed control character. Dovecot, FileMaker and Opera remain estimates. See the [image readers](image-ends.md) for additional RW2 layouts.
* Additional estimates cover IIRS Olympus files, RED2, PICT without a matching EndPic, Acronis v1, and v2 without a footer. The last case drops trailing zero sectors within the estimate. The usual estimate ceiling is 16 MiB, subject to the available range and later accepted hits. FreeHand uses its length field and RW2 may use a larger referenced end.
* Walks are bounded by the selected range, read budget and format limits. Variable record walks typically allow 1,048,576 entries. TIFF traversal allows 128 directories, FITS allows 65,536 header blocks, and HDF4 uses 31-bit file lengths. Damaged, nonstandard or fragmented files can be rejected or end at the last complete record. Strict CIFF, object trailer and compound-file checks can reject files accepted by a signature-only scan.
* These probes return extension, size and integrity. Original names and capture dates from optional metadata are not restored here.

## FreeHand AGD1 index

The big-endian length at byte 8 points to a dictionary. Rescue requires
unique type IDs, three terminated fields per entry, a printable first
field, and a counted list whose IDs all resolve. At least one referenced
type must be Path, Group, Layer, List or CompositePath. The dictionary
and list count must fit in 64 KiB, with up to 1,024 entries, fields of up
to 255 bytes and up to 1,048,576 record references. The size includes
the last ID. This checks the index structure without rendering the drawing
or validating the payload of every object. Unreferenced data can follow.

The independent Rust implementation uses layout information from the
libfreehand project’s [0.1.2 source release](https://deb.debian.org/debian/pool/main/libf/libfreehand/libfreehand_0.1.2.orig.tar.xz)
(MPL 2.0), specifically `src/lib/FHParser.cpp` and `src/lib/tokens.txt`.
Rescue does not link or distribute libfreehand.

## Checks on shortened estimates

Before publishing a built-in estimate shortened by a later file, a
fragment or the estimate limit, Rescue runs its validator on the shorter
range. This preserves required fields, minimum lengths, page rounding and
text boundaries. A new check can reject the estimate or shorten it
further. It cannot promote the estimate to a verified file. Custom
signatures and explicitly requested partial files use separate rules.
The [regressions](../tests/estimates.rs) cover BFA, Dovecot, eCryptfs,
FreeHand, FileMaker, SeeNez and Opera preferences.

A 512 KiB synthetic image placed six samples at consecutive 64 KiB
intervals. PhotoRec at the [pinned revision](../NOTICE) used
`partition_none,blocksize,512,search`. Rescue used
`--extended --formats bfa,fp7,fh5,snz,win`. These fixtures exercise
specific header and length rules, without proving application compatibility.

| Sample | PhotoRec bytes | Rescue bytes | Rescue evidence |
| --- | ---: | ---: | --- |
| BFA, declared 600 bytes after a 35-byte header | 65,536 | 65,536 | Lower bound only |
| FP7 with Pro 12 marker | 65,536 | 65,536 | Whole 4 KiB pages |
| FH5 with declared length 4,300 and no dictionary | 8,396 | 8,396 | Declared length plus 4 KiB |
| FH5 with two types and 5,000 references | 8,192 | 14,131 | End of the checked record list |
| SeeNez with a `.snz` reference | 17 | 17 | Text prefix |
| Opera preferences | 44 | 44 | UTF-8 text prefix |

The pinned `fidentify --check` rejected an all-zero Dovecot probe and
accepted one with a nonzero byte at 81,921. Its length checks can differ
from carving. For example, it accepted a 634-byte BFA sample requiring
635 bytes. In `fidentify.c`, when no data callback is present, the
calculated size is set to the input length before the final check.
Rescue enforces the minimum in both identification and carving.

Run `cargo test --lib --no-default-features remain` for generated fixtures covering all families, corrupt records, split markers, cancellation and read limits. Development checks also used FFmpeg DV, MXF and FITS output, a CFITSIO checksummed image and an HDF4 library file.
