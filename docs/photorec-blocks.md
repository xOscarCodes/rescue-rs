# PhotoRec block estimates

Use [`options,paranoid_no`](photorec-cmd.md#block-estimates) to inspect
possible files that may fail a final format check. For example, to scan an
image for TIFF, MOV and TAR candidates on a 4 KiB grid, run

```sh
rescue recover disk.img -o recovered --photorec-cmd \
  'partition_none,fileopt,everything,disable,tif,enable,mov,enable,tar,enable,options,paranoid_no,blocksize,4096,wholespace,search'
```

Every copy produced by these readers has `Estimated` integrity and an
`.estimated.` filename. It can contain unrelated data or lack part of the
file. Verify the contents independently. An accepted header can terminate
the previous estimate even if a later streaming error discards the new
candidate. Block rounding never adds bytes past the next accepted header,
selected range, free run, per-file limit or 16 MiB estimate cap. Quotas,
cancellation and the probe read budget still apply.

## Additional readers

The following 24 PhotoRec selectors extend the original
[14 families](photorec-cmd.md#block-estimates). The MOV selector maps
to `mp4` in Rust. The table describes what happens when no other header
or limit intervenes.

| Selector | End of estimate |
| --- | --- |
| `aif`, `cab`, `djv`, `ico` | Block covering the FORM, Cabinet or DjVu length, or the furthest referenced icon image |
| `au`, `iso`, `mkv` | Declared end when known. Unknown AU or EBML sizes and disagreeing ISO byte orders run to the next header |
| `mov` | Block containing the next invalid or unknown atom header. A 64-bit size can require another block. The JP2 brand runs to the next header |
| `mid` | Block containing the first non-track header with one byte of lookahead |
| `flv` | Invalid tag stops in the current block. A contradictory previous-tag size discards the candidate |
| `flac` | Next header after metadata checks. A reserved metadata type discards the candidate |
| `psd`, `psb` | Next header unless the color-mode length is invalid or an oversized PSB layer triggers a stop |
| `doc`, `tif` | Next header after basic OLE or TIFF checks. Common stream names and camera tags can change the suffix |
| `bz2`, `exr`, `lz`, `lzo`, `pcap`, `plist`, `rar`, `tar`, `xz` | Next header after registration, header and minimum-size checks |

The existing `riff` reader also follows raw AVI video chunks after an
empty `LIST movi`. It keeps the declared-length rules for WAVE, RMP3 and
WebP and the open-ended RIFX rule.

## Scope and comparison

The [pinned C scanner](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/psearchn.c)
checks candidate headers before processing each new block. The Rust scanner
defers streaming checks until it knows the candidate's upper bound. Aligned
MOV atoms at the exact previous atom end usually continue the stream.
A fresh `ftyp` can start another file. TAR normally suppresses another
header in its first member sector. When a TAR header itself finishes an
open file, the C scanner clears its previous block, so a signature 512 bytes
later can start a new candidate on a 512-byte grid.

These are bounded approximations. Header inspection uses at most 64 KiB.
OLE suffix detection covers common names in the first directory sector
and keyword hints. TIFF suffix detection checks the first directory, its
Exif directory and the next directory within that window. Unusual directory
layouts, embedded signatures and other stream-specific suppression rules
can change the results. The Rust CAB trigger also requires four zero bytes
after `MSCF`. Identification and validated fragment searches keep their
ordinary checks.

[The fixture](../tests/photorec_blocks.rs) places 56 synthetic cases in a
temporary raw image, including 12 rejected headers or streams. The portable
test checks recovered
bytes, extensions and estimate labels on 512-, 1024- and 4096-byte grids.
The ignored test repeats the byte and extension comparison with a trusted
[pinned PhotoRec build](comparison/versions.json). Set `REFERENCE_BIN`
to the directory containing the executable before running the second command.

```sh
cargo test --locked --test photorec_blocks
cargo test --locked --test photorec_blocks -- --ignored
```
