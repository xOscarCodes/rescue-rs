# Structural ends for documents and data files

These checks run after a registered extended signature and its existing header checks. They can establish a structural boundary for the layouts below. Unsupported layouts and inconsistent or incomplete structures retain the usual estimate. An end offset alone cannot verify the contents.

| Key | Evidence used to find the end |
| --- | --- |
| `3dm` | Follow top-level openNURBS chunks from the initial comment. Require the EOF chunk to contain its own end offset. Versions 2–5 use four-byte lengths and 50–90 use eight. |
| `acb` | Count UTF-16 strings and RGB, Lab or CMYK records. Include a recognized eight-byte spot or process suffix. |
| `asl` | Skip the declared pattern section and walk the counted style blocks with descriptor version 16. |
| `csh` | Walk the counted shape records, aligning each name and checking shape version, identifier size and first path selector. |
| `db` | For little-endian Berkeley hash and B-tree files, check the page size, metadata type and the page number stored on the declared last page. Other DB signatures retain estimates. |
| `dcm` | Read Part 10 file metadata and walk ordered elements of known length for implicit or explicit VR little endian. Require terminal Data Set Trailing Padding or a retired Length to End field that matches an element boundary. Pixel Data can precede more elements. The reader skips element payloads except the transfer syntax and length fields. |
| `dsstore` | Check the Bud1 allocation table, DSDB superblock and root node reference. Use the end of the highest allocated block. This recovers the active allocation range and can omit trailing free space. |
| `dta` | The upstream SPSS label covers Stata releases 113 and 114 here. Check column descriptors, expansion fields, row width, observation count and value-label tables. Require all referenced tables. |
| `dvi` | Walk version 2 opcodes, including specials and font definitions. Check page links, page count, scale factors and POST_POST pointer. Include the final run of 223 bytes through a four-byte boundary. |
| `sav` | Walk a little-endian SPSS layout 2 dictionary. Check the declared case width against variable records. Use the case count for plain rows or require the compression end code after the expected number of cells. |
| `tz` | Use TZif v1/v2 counts. For v2 include the second block with 64-bit times and the newline-delimited footer. |
| `wks` | Follow Lotus record sizes from BOF to a zero-length EOF. The first logical stream can omit appended data. |

All offsets are relative to the selected view. Loops have explicit limits, including 65,536 DICOM elements, 1,048,576 Lotus records and 8,388,608 DVI instructions. Extra data that resembles optional label tables or padding can extend the inferred end. No original filename or timestamp is inferred.

Run `cargo test --lib --no-default-features boundaries::documents` for generated cases with trailing bytes, truncation, inconsistent fields and cancellation.
