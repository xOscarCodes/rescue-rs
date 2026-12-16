# Export a Digital Forensics XML report

Use `dfxml` on a completed carving directory. Choose a new report path
outside that directory so the report itself does not become an unexpected
file on the next verification.

```sh
rescue dfxml recovered -o report.xml
```

Rescue checks the manifest, file names, sizes, SHA-256 hashes, fragment
ranges, directory entries and run summary. It publishes the report only
after all checks pass. A failed check, cancellation or existing destination
prevents publication. Use `rescue verify recovered` to inspect failures.
The exporter stages XML on the destination filesystem. Allow space for
about twice the final report size.

This verifies agreement with the local manifest. The exporter does not
authenticate the manifest or reopen the source image. The manifest records
neither original timestamps nor the source path, so the XML omits them. The
file names are the recovered names on disk.

## Read the byte runs

The report follows PhotoRec's DFXML 1.0 carve report layout. The
`source/volume/byte_runs` element describes the selected scan range in
bytes. This range can include areas skipped by a free-space scan. A
`fileobject` contains the file name, saved length, byte runs and the
verified SHA-256 digest. An estimated or partial file retains its filename
suffix. A matching digest does not guarantee a complete or usable file.

| Attribute on a file's byte run | Meaning |
| --- | --- |
| `offset` | Logical byte position in the recovered file, following PhotoRec |
| `file_offset` | Same position for readers that use this spelling |
| `img_offset` | Absolute byte offset in the source image or decoded evidence stream |
| `len` | Exact number of recovered bytes in this run |

Concatenate runs in document order. Sorting by `img_offset` can corrupt a
fragmented file. For example, the reordered PNG from
[the fuzz fixtures](../fuzz/seed_fragments.py) produced these runs.

```xml
<byte_runs>
  <byte_run offset="0" file_offset="0" img_offset="0" len="512"/>
  <byte_run offset="512" file_offset="512" img_offset="2048" len="512"/>
  <byte_run offset="1024" file_offset="1024" img_offset="512" len="432"/>
</byte_runs>
```

Reconstruction from the image yielded 1,456 bytes and the same SHA-256
as the saved PNG. The Rust library entry point
`rescue::dfxml(dir, output, &cancel)` returns the number of file objects
in an `io::Result<u64>`.

## Check against PhotoRec

An independent [Python check](../tools/compare_dfxml.py) parsed the XML,
reconstructed the saved files from the bundled image, and verified the
Rescue hashes. Both [reference builds](comparison.md) agreed on all 13
start offsets. Ten saved files had identical lengths and hashes. PhotoRec
saved 1,048,576 bytes each for gzip, TAR and TIFF. Rescue saved 298,
2,560 and 41,612 bytes respectively. The original TAR contains 7,680
additional bytes of optional padding.

PhotoRec can describe whole allocation blocks even for files that it trims
on disk. The comparison uses PhotoRec's `filesize` to trim its concatenated
runs and requires Rescue's run lengths to sum to exactly `filesize`.

To reproduce from the source root, put `rescue` and `photorec` on your
path and run in a fresh test directory.

```sh
repo="$PWD"
mkdir dfxml-check
cd dfxml-check
gzip -dc "$repo/examples/sample/image.dd.gz" > demo.dd
rescue recover demo.dd -o recovered
rescue dfxml recovered -o rescue.xml
photorec /d reference /cmd demo.dd partition_none,search
python3 "$repo/tools/compare_dfxml.py" recovered rescue.xml reference.1
```
