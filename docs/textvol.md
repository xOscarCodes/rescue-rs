# Text, volume images and short signatures

These PhotoRec probes read a bounded range of the original image. The scanner uses the family key to select a probe. The resulting file may have a more specific suffix. **Estimated** lengths can end early or include neighboring bytes. A **structural** length follows a recognized layout or terminator. It does not certify every record, verify a filesystem or decrypt a file.

| Family | Recognition and end rule |
| --- | --- |
| txt | Classifies scripts, source code, configuration, tabular data, web pages and prose. Most lengths are estimated. A closing HTML or vCard marker, or the byte count and trailing plist in Apple Mail EMLX, gives a structural length. |
| fasttxt | Recognizes PhotoRec’s named text headers, including scripts, source, mail, calendar, playlists, registry exports, ASCII STL and XML. The result uses a format-specific suffix. Plain streams are estimated. XML, RTF, ER Mapper headers and certain explicit closing markers give structural lengths. |
| snz | Requires a DEFAULT line and a .snz reference in the first 512 bytes. The length is estimated. |
| xml | This key specifically selects the Symantec GETRS encrypted container, with a UTF-16LE header and at least 512 bytes. Its end is estimated. Use **fasttxt** for ordinary declared XML. |
| dbf | Checks dBASE III date and reserved fields, descriptor widths, header terminator, and first and last record flags. Counts records and includes an optional final 0x1A byte. |
| ecryptfs | Checks the XOR marker and plaintext length. Recognized encrypted headers with explicit extent geometry use rounded data plus metadata. Other matching headers use an estimate capped at plaintext length plus 1 MiB. |
| ext2 | Checks the group-zero ext2, ext3 or ext4 superblock and computes the image length from block count and block size. Includes the high count words when the 64-bit feature is set. |
| fat | Checks the FAT12, FAT16 or FAT32 boot sector, cluster count, root geometry and table capacity. Uses the declared volume size. The upstream subdirectory marker is a non-recovery hint. |
| gsm | Checks the 0xD frame prefix on every complete 33-byte frame in the first sector, with at least three frames. Counts subsequent complete frames until the prefix fails. |

## Text limits

The scanner can reject weak matches in memory using up to one sector. Generic prose needs at least 100 bytes of text, a line feed within the first 512 bytes and a case-folded index of coincidence between 0.03 and 0.90. Known scripts and other specific cues can match shorter text. Classification samples up to 2 KiB. It can miss short notes, long unbroken lines, uncommon encodings or data whose byte statistics resemble noise. Text detection preserves original bytes. It uses heuristics for code, delimiters and legacy single-byte text.

Generic text stops at a disallowed byte, the view boundary or 16 MiB. HTML, calendar, vCard, ER Mapper and STEP markers can span two reads. RTF tracks group depth, escapes and binary runs. XML uses a streaming event reader, checks tag matching through the first root, and includes one following line break. It handles UTF-8 with or without a BOM and BOM-marked little-endian UTF-16 for registered XML headers. It does not resolve external entities or validate schemas. XML and RTF require closure within the 16 MiB probe window. XML nesting is limited to 512 and element names to 1,024 UTF-8 bytes.

ASCII STL under `fasttxt` can end structurally after one named or unnamed
solid. Rescue requires a matching closing name and at least one complete
facet. It checks each normal, three vertices with finite coordinates, loop
and facet delimiters. The structural reader accepts ASCII lines up to
1,024 bytes and a total of up to 16 MiB. Other text layouts can still
return estimates. A synthetic 128-byte single-facet example followed by
15 unrelated text bytes and a zero byte ended at 128 in Rescue. The
pinned `fidentify --check` reported 143.

The extent interface reports an extension, size and integrity level. It does not restore embedded titles, source filenames or timestamps. Multi-part upstream suffixes use the last alphanumeric component.

## Tests

Run **cargo test --lib --no-default-features textvol** for synthetic images with nonzero source offsets, corrupt sizes and markers, text noise, cross-buffer footers, escaped and binary RTF, XML variants, split surrogate pairs and exhausted probe budgets.
