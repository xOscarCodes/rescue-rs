# Differential tests against PhotoRec and TestDisk

Rescue 0.6.0 recovered **52 of 53 original byte sequences exactly** with
`--extended`, 43 with default settings and **all 53** when supplied the
known TAR record size in extended mode. PhotoRec recovered 32 exactly in its
default whole-image search. These counts describe two deliberately simple,
zero-filled images. They cannot predict recovery from used or damaged media.

The primary comparison used the [upstream revision in NOTICE](../NOTICE),
`1656893508ab347212b9694e3fef40e6c26c3be4` (7.3-WIP). A second run used Debian
7.2. Both reference builds gave identical PhotoRec carve and TestDisk partition results. See the [pinned build
metadata](comparison/versions.json) and [Debian metadata](comparison/versions-7.2.json)
for optional libraries, Python, FFmpeg and executable hashes. The pinned run used the Linux 0.6.0 CLI. The [0.5.0 results](comparison/carves-v0.5.0.csv) and [build metadata](comparison/versions-v0.5.0.json) are retained. The Debian run predates the TGA, JAR and ABR changes.

Other comparisons address different questions.

| Evidence | Scope |
| --- | --- |
| [Isolated PhotoRec carves](carving-comparison.md) | 782 recoverable registrations, two PNG controls on every image and the bytes written by both tools |
| [Nonempty variants](variant-checks.md) | 24 targeted files with checked upstream labels and exact Rust output |
| [Scattered files](fragment-comparison.md) | 25 fragmented layouts plus five intact and five overwritten controls |
| [Disk interpretation](architecture.md#verification) | 16 TestDisk layouts and 30 PhotoRec selections across seven architectures |
| [Filesystem exports](filesystem-comparison.md) | 63 file cases on ten images across eight filesystems, including 20 deleted entries |

## Carved files

The [full table](comparison/carves.csv) records the original and saved lengths,
extensions and SHA-256 digests. The harness uses the absolute start from Rescue's
JSON events and PhotoRec's XML byte runs. It compares the bytes on disk even
when a tool chose a different suffix. It runs Rescue verification independently.

| Run | Exact bytes | Short prefix | Original plus trailing bytes | Missing | Extra outputs |
| --- | ---: | ---: | ---: | ---: | ---: |
| Rescue default | 43 | 1 | 0 | 9 | 0 |
| Rescue extended | 52 | 1 | 0 | 0 | 0 |
| Rescue `--photorec-compat` | 52 | 1 | 0 | 0 | 0 |
| Rescue `--extended --tar-blocking-factor 20` | 53 | 0 | 0 | 0 | 0 |
| PhotoRec `partition_none,search` | 32 | 1 | 10 | 10 | 0 |

- Without a blocking factor, Rescue stopped TAR at 2,560 bytes, after the two zero end blocks. The original included 7,680 more bytes of optional record padding. The supplied factor preserves the remaining zeros in the record. Use it only if the writer’s blocking factor is known. All three extended searches recovered the 1,674-byte TGA from its validated footer. Default mode and PhotoRec missed it.
- Extended mode added EML, HTML, ICS, binary plist, PYC, SVG, TGA, TXT and XML. The EML output was labeled TXT. All Rescue modes labeled JAR correctly.
- PhotoRec cut CAF one byte short. It included trailing data for gzip, TAR, TIFF, bzip2, EXR, FLAC, JP2, PCX, plist and torrent. It missed AAC, DPX, EML, FITS, PBM, PGM, PPM, PYC, TGA and TXT.
- On the individual originals, `fidentify` returned 46 labels and `fidentify --check` retained 45. DPX lost its label with checks enabled. A label does not establish successful carving.

The [bundled sample](../examples/sample) supplies 13 originals at 1 MiB
intervals. The harness verifies their recorded hashes before running the
comparison. It generates 40 more files and places them at 512 KiB intervals
on a second image. FFmpeg encodes and decodes 24 of those files. The rest
come from Python's standard library and small format-specific generators.
All inputs are contiguous and sector aligned. Zero padding and the distance
to the next header strongly affect estimates. No tests here measure fragmented
recovery, metadata recovery, physical devices or recovery speed.

### A false positive caught by the comparison

The [released v0.3.0 binary](comparison/versions-v0.3.0.json) from `143fb8e`
recovered 51 exact originals with `--extended`. But it wrote **47 extra
Dovecot estimates**, 12 on the demo and 35 on the generated image. Each was
81,920 zero bytes immediately before a real file. The scanner had truncated
a candidate at the next header, leaving only padding. The [earlier
table](comparison/carves-v0.3.0.csv) contains every extra offset and digest.
At `328c0cc` all 47 disappeared and all 53 original rows stayed identical. Subsequent changes added one exact recovery and corrected the JAR label.

## Checked fidentify labels

The [fidentify comparison](comparison/fidentify.csv) covers all 790 registered
headers, including eight entries disabled for recovery. Each 64 KiB probe
contains the registered signature at its original offset with zero padding.
The two programs ran with `--check`. In the first pass, all families were
eligible. In the second, each input was restricted to its original `+HINT`.
Both runs matched every **label or unknown** decision.

| Selection | Same label | Both unknown | Different results |
| --- | ---: | ---: | ---: |
| Unrestricted | 180 | 610 | 0 |
| Original selector | 183 | 607 | 0 |

The [plain label comparison](identify-raw.md) also checks 790 unrestricted and 790 selected registrations without `--check`. These are synthetic header comparisons. They do not compare recovered
lengths, timestamps or the full set of possible inputs. In particular,
a [header-only label](identify-legacy.md) can carry no size or integrity
rating. The dedicated [fidentify interface](identify.md#use-fidentify-syntax)
follows upstream label spelling and early header precedence. The scanner
below requires its own recovery checks before returning a candidate.

```sh
REFERENCE_BIN=/path/to/testdisk/src python3 -B tools/compare_fidentify.py result.csv --rescue target/release/rescue
diff -u docs/comparison/fidentify.csv result.csv
```

## Signature probes

[790 probe rows](comparison/headers.csv) correspond in order to
[src/signatures.json](../src/signatures.json), starting at index zero.
Each isolated 64 KiB buffer contains only the registered magic at its
specified offset and zeros elsewhere. There are 775 distinct offset and
magic pairs. Repeated registrations remain separate. Most buffers lack
fields, payloads, checksums or terminators required for a valid file.
**Neither a match nor a rejection proves a correct parser.**

| Probe comparison against 7.3-WIP | Same label | Different labels | fidentify only | Rescue only | Neither |
| --- | ---: | ---: | ---: | ---: | ---: |
| All 790 registrations, unrestricted | 158 | 9 | 71 | 0 | 552 |
| 782 recoverable registrations, selected family with checks | 158 | 4 | 19 | 0 | 601 |

The table compares scan validators. See [plain fidentify results](identify-raw.md) for the separate identification interface. The unrestricted result compares `fidentify` with Rescue's extended scan
at byte zero. The CSV separately records `fidentify --check`. Rescue always
runs its scan validators. Unrestricted recognition can match a different
family, especially Dovecot on a zero prefix.

The second row limits Rescue to `--formats KEY` and requests the upstream
hint via `fidentify +HINT --check`. It excludes eight registrations whose
upstream hint disables recovery. The 782 remaining rows cover 342 distinct
Rescue keys. The four spelling differences are DB/db, cp_/cp,
DS_Store/dsstore and MYI/myi. Both QuarkXPress headers now survive embedded, shorter matches. The 19 upstream-only
rows include FLAC and EXR probes even though Rescue recovered both complete
fixtures exactly. Some upstream formats have no final check.

The C labels in the [Debian 7.2 probes](comparison/headers-7.2.csv) differed at four indices.
7.2 labeled the HDF5 probe at 213 as HDF and lacked the labels for Maxis at
275 and wallet at 747 and 748. An unrecognized hint can make `fidentify`
fall back to all families on another version.

## Partition extents

Both tools matched all [six expected layouts](comparison/partitions.csv)
on 8 MiB images. The cases cover a blank image, primary MBR entries, a
logical partition inside an extended container, intact GPT, a corrupt
primary header CRC and a missing primary GPT header. The backup GPT remains
valid in the last two cases. The harness compares `rescue inspect` with
`testdisk -lu` using start sector plus sector count. It excludes the extended
container and uses 512-byte sectors. The partitions contain no filesystems.
These six fixtures check current partition listings only. The [damaged partition comparison](partition-recovery.md) measures deep discovery, table reconstruction and file export on 24 additional cases.

## Reproduce on Linux

Use Python 3.11 or newer, a release Rescue CLI, FFmpeg with libmp3lame,
libvorbis, libopus and libvpx, plus PhotoRec, TestDisk and fidentify on
`PATH`. Debian provides the three reference tools in the `testdisk` package.
For the pinned reference, build a trusted checkout of the revision above
with GCC, Autotools, pkg-config, JPEG and zlib development headers.

```sh
(cd /path/to/testdisk && autoreconf -fi -I config -I m4 &&
  ./configure --disable-qt --without-ncurses &&
  make -C src testdisk photorec fidentify)
export PATH="/path/to/testdisk/src:$PATH"
cargo build --locked --release
python3 tools/compare.py comparison-run --rescue target/release/rescue
diff -u docs/comparison/carves.csv comparison-run/carves.csv
diff -u docs/comparison/headers.csv comparison-run/headers.csv
diff -u docs/comparison/partitions.csv comparison-run/partitions.csv
```

The [harness](../tools/compare.py) requires a new output directory. It runs
in a temporary directory with isolated settings and checks that the input
images stayed unchanged. It treats reported differences as data. Missing
tools, failed subprocesses and incomplete reports stop the run. Compare
the CSV files to detect regressions. Encoder versions, optional libraries
and the CPython bytecode version can change the generated inputs. Check
the original hashes before interpreting a change in results.
