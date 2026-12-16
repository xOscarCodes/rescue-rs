# Carving isolated signature probes

See also [the same signatures on pseudorandom data](registration-probes.md). That experiment includes a case where the reference output contains synthetic zeros.

## Compatibility recovery in 0.6.0

The [compatibility run](comparison/carving-compat.csv) uses the same synthetic
inputs and pinned PhotoRec executable as the extended-mode baseline. With
`--photorec-compat`, **181 of 782 probes produced identical bytes and suffixes**.
Both programs skipped the other 601. Both PNG controls matched on every image.
There were no extra outputs. Of those 181 matches, Rescue labeled 167 estimated
and 14 structural. These images test decisions on mostly incomplete headers.
They cannot measure recovery accuracy on real files.

```sh
REFERENCE_BIN=/path/to/testdisk/src python3 -B tools/compare_carving.py compatibility.csv --photorec-compat
```

The [fallback reader](photorec-fallback.md) covers the 19 registrations listed
below, and the scanner preserves the four original label spellings. The default
and extended readers retain their stricter behavior.

## Extended baseline

[All 782 probe rows](comparison/carving.csv) compare the files written by
PhotoRec 7.3-WIP at the [pinned revision](../NOTICE) and Rescue 0.5.0 at
`39c63e6` on Linux. These artificial probes test how the carvers treat
sparse data and a following file. Most lack required fields or payloads.
**These counts cannot predict recovery rates for real files.** See the
[separate comparison with complete originals](comparison.md) for that experiment.

| Result at the probe start | Registrations |
| --- | ---: |
| Identical bytes and suffix | 158 |
| Identical bytes, different suffix | 4 |
| Both saved, different bytes | 0 |
| PhotoRec only | 19 |
| Rescue only | 0 |
| Neither saved | 601 |

Of 162 shared outputs, Rescue marked 148 as estimated and 14 as structural.
In 141 cases both tools saved the full 81,920 bytes up to the next PNG,
including filler. Identical estimates establish agreement on this layout
without establishing the correct end of a file. Both tools also saved both
PNG controls exactly on every image. Neither saved any extra files.

## Differences

PhotoRec wrote `DB`, `cp_`, `DS_Store` and `MYI` where Rescue wrote `db`,
`cp`, `dsstore` and `myi`. The bytes matched in all four cases.

Of the 19 PhotoRec-only results, 12 extended to the following PNG. The
others ranged from 15 to 65,773 bytes. The following table groups those
19 probes by what the Rescue readers check.

| Inventory index | Probe | What the probe lacks |
| --- | --- | --- |
| 56 | CHE | A record after the 25-byte header |
| 132, 150–151 | EXR, FLAC | Image attributes or a 34-byte STREAMINFO block |
| 140 | FBX | Binary marker, version, nodes and final magic. PhotoRec's eleven-zero footer search plus 237 bytes reached 65,773 in this fixture. |
| 144, 331 | FDS, NES | Any disk side or program ROM. PhotoRec saved the two 16-byte headers. |
| 256, 268 | LZIP, LZOP | Valid dictionary size or supported version and method |
| 336 | Ogg | A beginning-of-stream page with data. PhotoRec saved a 27-byte empty page. |
| 344–345 | PCAP | Nonzero snapshot length and a packet record |
| 355, 453–454 | Binary plist, TAR | A consistent offset table and trailer, or a named entry with a valid header checksum |
| 538, 557, 562 | HTML, UTF-16 XML, MOL2 | Text beyond the prefix or a complete XML document |
| 733 | Vault | The expected terminating identifier |

## Method

[The harness](../tools/compare_carving.py) reads [the inventory](../src/signatures.json)
in order. The zero-based index includes gaps for eight non-recovery
registrations. Repeated signatures keep their own rows. Each recoverable
registration gets its own 160 KiB image.

- A known 69-byte PNG at byte 512 serves as a control.
- A 64 KiB zero buffer at byte 4,096 receives the registered magic at its
  specified offset. This is the same lead as in the label comparison.
- The next 16 KiB contain `0xa5`. A second copy of the PNG starts at byte
  86,016. All remaining bytes are zero.

Both tools search the whole image with 512-byte alignment and only the
selected family plus PNG enabled. PhotoRec uses `fileopt` with the original
hint. Both `DB` and `db` are enabled for Rescue's combined `db` key.
Rescue uses `recover --extended --threads 1` and verifies each output
directory. The script checks the read-only input after each run.

The harness pairs outputs by the first PhotoRec DFXML image offset and
Rescue's JSON offset. It compares saved bytes directly and records actual
suffixes, lengths, SHA-256 digests and Rescue's integrity classification.
Empty fields indicate no output. Every probe is recorded. Additional rows
report unexpected starts (`extra`) and any missing or changed PNG
(`control` or `boundary`). An absent file alone cannot tell which callback
ran or why a carver rejected the input.

## Reproduce on Linux

Use Python 3.11 or newer and a trusted build of the [pinned PhotoRec
revision](comparison.md#reproduce-on-linux). The reference build used GCC
14.2, libjpeg-turbo 2.1.5 and zlib 1.3.1 without curses. The harness prints
binary and inventory hashes. It requires a new CSV path.

```sh
cargo build --release --locked
REFERENCE_BIN=/path/to/testdisk/src python3 -B tools/compare_carving.py carving.csv
diff -u docs/comparison/carving.csv carving.csv
```

Use `--rescue /path/to/rescue` or `--photorec /path/to/photorec` for other
binary locations. Differences are recorded as data. Missing executables,
failed processes, incomplete verification or changed input stop the run.
