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
| pct | Validate PICT rectangles and look for an EndPic opcode at candidate lengths, allowing a wrapped 16-bit size with or without the 512-byte prefix. |
| mig, spf, tib, vault | Follow Windows migration streams, look for the ShadowProtect terminal sector, check the reversed Acronis v2 signature at a sector end, or match the SafeBoot trailer pattern across read boundaries. |

## Estimates and limits

* Dovecot requires 80 KiB of zeros followed by two bytes that are not both zero. This pattern can occur in unrelated data. FreeHand 5 allows up to 4 KiB after the declared size. FileMaker checks the secondary HBAM marker and rounds down to a whole page, with fmp12 for Pro 12. Opera preferences stop at invalid UTF-8 or a disallowed control character. These four families and RW2 always return estimates.
* Additional estimates cover IIRS Olympus files, RED2, PICT without a matching EndPic, Acronis v1, and v2 without a footer. The last case drops trailing zero sectors within the estimate. The usual estimate ceiling is 16 MiB, subject to the available range and later accepted hits. FreeHand uses its length field and RW2 may use a larger referenced end.
* Walks are bounded by the selected range, read budget and format limits. Variable record walks typically allow 1,048,576 entries. TIFF traversal allows 128 directories, FITS allows 65,536 header blocks, and HDF4 uses 31-bit file lengths. Damaged, nonstandard or fragmented files can be rejected or end at the last complete record. Strict CIFF, object trailer and compound-file checks can reject files accepted by a signature-only scan.
* These probes return extension, size and integrity. Original names and capture dates from optional metadata are not restored here.

Run `cargo test --lib --no-default-features remain` for generated fixtures covering all families, corrupt records, split markers, cancellation and read limits. Development checks also used FFmpeg DV, MXF and FITS output, a CFITSIO checksummed image and an HDF4 library file.
