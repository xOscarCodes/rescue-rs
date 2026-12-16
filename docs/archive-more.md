# Additional archive and binary file boundaries

When an initial probe can only estimate a length, these checks can promote the result to **structural**. They cover contiguous files. If the records are incomplete, unsupported or outside a parser limit, the original estimate may still appear. Estimates can include unrelated data. Structural recovery can omit unreferenced padding, optional extensions or damaged trailing records.

| Format key | How the parser finds the end | Limits and caveats |
| --- | --- | --- |
| `apple` | Reads the AppleDouble v2 entry table and checks that nonempty ranges follow the table and do not overlap. | Up to 4,096 entries. Empty descriptors do not extend the result. |
| `binvox` | Parses a version 1 text header and counts binary runs until they fill the declared voxel grid. | Header up to 4 KiB, dimensions up to 65,536 each and at most 16,777,216 runs. |
| `cp` | Counts SZDD mode A literals and backreferences until the declared expanded size is reached. | Up to 64 MiB of logical data. No payload checksum is available. |
| `it` | Follows Impulse Tracker 2.x pointers to instruments, samples, patterns and the song message. Uses sample widths, channel counts and packed block lengths. | Up to 65,536 packed blocks. Tracker-specific extensions beyond referenced data can be omitted. |
| `kdbx` | Checks the KDBX 4 outer header and its public SHA-256, then follows length-prefixed blocks through the zero-length terminator. | Up to 1 MiB of header data, 1 million blocks and 64 MiB per block. No credentials, decryption or authentication checks. KDBX 3 remains estimated. |
| `mat` | Walks little- or big-endian MATLAB Level 5 matrices and zlib-compressed matrices. Checks array flags and dimension headers. | Up to 65,536 records and 128 MiB of cumulative decompression. A stream ends at the first unrecognized element type. |
| `plist` | Continues the standard binary plist trailer search beyond 16 MiB. Checks the root index and every offset against the object area. | Searches up to 128 MiB. Limits the offset table to 1 million objects and cumulative table reads to 8 MiB. |
| `xar` | Inflates the XML table of contents and takes the furthest stored extent among member data, extended attributes, signatures and the table digest. | Compressed and expanded tables up to 16 MiB each. Limits XML depth to 128 and events to 1 million. No signature or member checksum verification. |

Run `cargo test --locked --no-default-features --lib boundaries::archive` for generated fixtures, malformed fields, truncation and cancellation checks.

During development the probes also read compressed and uncompressed SciPy MAT files, a Python `plistlib` binary plist over 16 MiB and an XAR archive written by libarchive. The XAR writer appended 20 unreferenced bytes duplicating the start of the compressed table. The recovered extent excluded those bytes and libarchive read the complete member from that extent.
