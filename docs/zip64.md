# ZIP and ZIP64 recovery

Use the `zip` format for classic ZIP, ZIP64 and ZIP-based Office documents. The default per-file limit is 1 GiB. To search for archives up to 8 GiB and include the optional WinZip `PK00` prefix, run

```sh
rescue scan disk.img --formats zip --extended --max-file-size 8589934592
```

The scanner looks for a local file header. It skips payloads with known compressed lengths and searches for an end record when lengths are unknown. For a single-volume ZIP64 archive it checks the locator, the length of the ZIP64 end record, directory positions, member counts and the remaining classic fields. The recovered extent includes the archive comment. Offsets must consistently include or exclude the optional prefix.

Members can use ZIP64 sizes even when the archive has a classic end record. The parser reads the ZIP64 extra fields in [PKWARE APPNOTE](https://pkware.cachefly.net/webdocs/casestudies/APPNOTE.TXT) order, matches local and central names, rejects overlapping records and checks descriptors with or without signatures. Member names are never used as output paths. Recovery copies the archive as a single file.

**Integrity is structural.** The parser checks CRC-32 for unencrypted STORE members and streams unencrypted DEFLATE members that fit the remaining 512 MiB expansion budget per archive. Other methods, encrypted data and DEFLATE members over budget receive structural checks only. A recovered archive can contain damaged members.

The limit is one million directory entries. The scanner's separate [read and hit limits](guide.md) also apply. Empty archives, multi-volume ZIP, encrypted directories and self-extracting program prefixes are outside this parser. [Fragment search](fragments.md) remains limited to classic ZIP.

## Tests

The standard tests include a virtual archive with member sizes and offsets beyond 4 GiB. The optional Python test generates seekable and streaming archives, a 65,536-member archive and a small archive with a ZIP64 offset field.

```sh
cargo test --locked --no-default-features --lib zip64
cargo test --locked --no-default-features --test zip64
# With python3 and zlib available
cargo test --locked --no-default-features --test zip64 -- --ignored
```
