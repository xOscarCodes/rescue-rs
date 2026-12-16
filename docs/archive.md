# Archive, executable and binary metadata recovery

The scanner supplies the matching PhotoRec signature and a bounded, seekable view beginning at the candidate. The archive module validates the header, measures the contiguous record when possible and passes I/O errors to the scanner. All reads use the same source, cancellation flag and probe budget. No decompression, decryption or execution is required.

| Family | How the end is found |
| --- | --- |
| ace | Follow main, file, recovery and authenticity blocks. Check the low 16 bits of each header's CRC accumulator and skip additional data. |
| axx | Follow AxCrypt headers up to type 63 and add its 64-bit payload length. |
| bac | Follow Bacula BB02 blocks until the identifier changes or block numbering restarts. |
| bz2 | Find bit-aligned block and end markers, combining stored block CRCs to check the stream trailer. |
| class, jks | Walk Java constants, members and attributes, or JKS v2 records, certificate chains and digest. |
| exe | Use PE32 or PE32+ section ranges, symbol information and the certificate directory. DLLs get the dll extension. Windows NE and DOS with i386 COFF have estimated ends. |
| gpg | Walk binary OpenPGP packets, including partial-body lengths. Marker-prefixed streams get the pgp extension. Old indeterminate encrypted data has an estimated end. |
| lzh | Follow LHA level 0–2 entries and consume the terminator when present. Check level 0 and 1 header sums. |
| lz | Look for the Lzip member size in the trailer. Estimate if the first 256 MiB contain no matching trailer. |
| lzo | Check the lzop header checksum and follow stored or compressed blocks to the zero-size terminator. |
| rpm | Read signed data size from the signature header. Estimate for legacy signatures and missing size tags. |
| torrent | Parse nested bencoded lists and dictionaries to the outer terminator. |
| jsonlz4 | Count LZ4 literal and match lengths until the Mozilla declared output length is reached. |
| plist | Match the binary plist trailer to its offset table and root object. Estimate for larger views if the first 16 MiB yield no trailer. |
| bfa, xar, prc, pyc | Validate the upstream header fields and estimate the end. The BFA length and compressed XAR table size give lower bounds. Python bytecode recognition uses the catalog's historical magic numbers. |

Estimates are bounded by the view and normally capped at 16 MiB. If a header establishes a larger minimum, the cap grows to that minimum. The scanner may shorten the result when another file starts. A structural end does not guarantee an intact payload. For example, the bzip2 check uses stored CRCs without recalculating them over decoded data. The compressed member probes stop at one member. PE overlays outside the measured ranges, fragmented data, recovered timestamps and renaming from embedded filenames are outside this module.

The probes limit work on malformed input. Examples include a 1 GiB bzip2 search, 96 PE sections, 65,536 OpenPGP chunks, 64 levels of bencoding and two million primitive reads per Java, torrent or Mozilla record. Limits can exclude valid oversized objects.

Run `cargo test --lib --no-default-features archive::tests` for portable fixtures, padded-image boundary checks, corrupt input, short reads, cancellation and budget tests.
