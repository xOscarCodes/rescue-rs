# ZIP and ZIP64 recovery

Use the `zip` format for classic ZIP, ZIP64 and ZIP-based documents, books and application packages. The default per-file limit is 1 GiB. To search for archives up to 8 GiB and include the optional WinZip `PK00` prefix, run

```sh
rescue scan disk.img --formats zip --extended --max-file-size 8589934592
```

The scanner looks for a local file header. It skips payloads with known compressed lengths and searches for an end record when lengths are unknown. For a single-volume ZIP64 archive it checks the locator, the length of the ZIP64 end record, directory positions, member counts and the remaining classic fields. The recovered extent includes the archive comment. Offsets must consistently include or exclude the optional prefix.

Members can use ZIP64 sizes even when the archive has a classic end record. The parser reads the ZIP64 extra fields in [PKWARE APPNOTE](https://pkware.cachefly.net/webdocs/casestudies/APPNOTE.TXT) order, matches local and central names, rejects overlapping records and checks descriptors with or without signatures. Member names are never used as output paths. Recovery copies the archive as a single file.

**Integrity is structural.** The parser checks CRC-32 for unencrypted STORE members and streams unencrypted DEFLATE members that fit the remaining 512 MiB expansion budget per archive. Other methods, encrypted data and DEFLATE members over budget receive structural checks only. A recovered archive can contain damaged members.

The limit is one million directory entries. The scanner's separate [read and hit limits](guide.md) also apply. Empty archives, multi-volume ZIP, encrypted directories and self-extracting program prefixes are outside this parser. [Fragment search](fragments.md) remains limited to classic ZIP.

## Package extensions

Use `--formats zip` for all these packages. The recovered file retains the complete archive and its ZIP family classification. Its filename extension reflects the member evidence below, adapted from TestDisk's `src/file_zip.c`. A package label does not establish authenticity, validate a digital signature or guarantee that an application can open the file.

| Archive evidence | Extension |
| --- | --- |
| `[Content_Types].xml` plus `word/document.xml`, `xl/workbook.xml`, `ppt/presentation.xml` or `visio/document.xml` | `docx`, `xlsx`, `pptx`, `vsdx` |
| Root `AndroidManifest.xml` | `apk` |
| `chrome.manifest` or `META-INF/MANIFEST.MF` (ASCII case-insensitive) | `xpi`, `jar` |
| First member `doc.kml`, `Song.xml` or `local.rdf` | `kmz`, `xrns`, `celtx` |
| First member `Document.xml`, `project.json` or `document.json` | `FCStd`, `sb3`, `sketch` |
| First member under `atlases/` named `atlas_ID` plus an identifier | `bbdoc` |
| First member `Home` immediately followed by `0` | `sh3d` |
| `QuickLook/Thumbnail.jpg`, `Index/Document.iwa` or `imsmanifest.xml` | `pages`, `numbers`, `notebook` |
| `mathcad/worksheet.xml` or `xsd/MindManagerApplication.xsd` | `mctx`, `mmap` |
| First stored `mimetype` declaring EPUB or OpenDocument text, graphics, spreadsheet or presentation | `epub`, `odt`, `odg`, `ods`, `odp` |
| First stored `mimetype` declaring Sun XML Writer, Draw, Calc or Impress | `sxw`, `sxd`, `sxc`, `sxi` |
| First stored `mimetype` declaring OpenRaster, Krita, Adobe InDesign IDML or Adobe XD | `ora`, `kra`, `indd`, `xd` |

The parser matches the full name in both the local header and central directory. First-member rules use physical archive order even when the central directory is reordered. Android and Mozilla markers take priority over a shared Java manifest. A `META-INF/` directory, a certificate or `classes.dex` alone cannot identify an APK. Existing Office name pairs take precedence.

The parser checks the initial `mimetype` only when it is unencrypted, stored without compression and at most 128 bytes long. Values must match exactly, with an optional final CRLF for EPUB. New markers require CRC-checked member data. The original Word, Excel and PowerPoint name pairs also work with opaque members. Without recognized evidence a structurally valid archive keeps `zip`. Names and MIME values cannot bypass the remaining ZIP validation.

## Tests

The standard tests include a virtual archive with member sizes and offsets beyond 4 GiB, subtype markers, conflicting metadata, reordered directory entries and invalid MIME data. The optional Python test generates seekable and streaming packages, a 65,536-member archive and a small archive with a ZIP64 offset field.

```sh
cargo test --locked --no-default-features --lib zip64
cargo test --locked --no-default-features --test zip64
# With python3 and zlib available
cargo test --locked --no-default-features --test zip64 -- --ignored
```
