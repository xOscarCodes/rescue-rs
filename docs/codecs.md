# Streamed media and NES 2.0 ROMs

Use `rescue scan disk.img --formats mkv,mp3` for media, or
`rescue scan disk.img --extended --formats nes` for cartridge images. These
readers return contiguous structural extents. A structural finding does
not establish that the content plays or boots. Scan length, maximum file
size, cancellation and the shared probe read budget still apply.

## Matroska and WebM

The `mkv` reader uses the EBML DocType to choose the output extension.
It recognizes unknown-size VINTs from one through eight bytes on Segment
and Cluster. It walks element boundaries according to
[RFC 8794 §6.2](https://www.rfc-editor.org/rfc/rfc8794.html#section-6.2)
and the [Matroska element hierarchy](https://www.matroska.org/technical/elements.html).
A new Cluster or a sibling such as Cues closes an open Cluster. The reader
skips sized payloads, so embedded IDs cannot end the file. A sized parent
always bounds its children. The header is limited to 64 KiB and each probe
has a budget of one million element inspections, including sibling checks.

The Segment must contain nonempty Info, Tracks and Cluster elements.
When the Segment or the Cluster is open, the reader checks the Cluster
for a timestamp and a SimpleBlock or a BlockGroup containing a Block.
It checks track-number encoding, flag bits, minimum payload sizes and
equal division of fixed laces. It does not decode codecs, validate track
references, verify checksums or unpack Xiph and EBML lace sizes.

An open Segment can end at the scan boundary, a new EBML document or the
first unrecognized element at a child boundary. An interrupted recording
can therefore yield a complete-looking prefix, and a future element type
can cause early termination. Adjacent valid elements can extend a finding.
A recognized element with a missing payload is treated as truncated.

## Free-format MP3

A zero Layer III bitrate index triggers a search for three compatible
headers, including when an ID3v2 tag precedes the audio. The MPEG version,
sample rate and channel count must match. Spacing between each pair must
agree after subtracting the earlier frame's padding bit. The reader allows
room for the header, optional CRC and side information, then walks that
spacing plus each frame's own padding. Indexed and free-format runs are
separate. Existing APEv2 and ID3v1 trailer checks still apply.

The search supports up to 640 kbit/s and reads at most 11,526 bytes to
infer spacing. The frame loop has a four-million-iteration limit. Two
frames alone are insufficient. False syncs at consistent distances can
mimic a stream, and adjacent compatible runs may merge. Audio data and CRC
values are not decoded or authenticated.

## NES 2.0

The opt-in `nes` reader selects [NES 2.0](https://www.nesdev.org/wiki/NES_2.0)
when bits 3 and 2 of byte 7 equal binary 10. The extent includes the
16-byte header, optional 512-byte trainer, PRG ROM and CHR ROM. The two
ROM sizes independently use 12-bit bank counts (16 KiB PRG and 8 KiB CHR)
or the exponent and odd multiplier byte encoding. The reader rejects
missing PRG, reserved header bits, arithmetic overflow and sizes over
the family limit. Additional miscellaneous ROMs have no lengths in the
header, so any nonzero miscellaneous count is unsupported. Legacy iNES
still uses the single-byte bank counts.

## Verification

Run `cargo test --locked --test variants_v3 --test media --test translated`.
The portable fixtures cover unaligned starts, following bytes, adjacent
streams, both unknown-size levels, malformed blocks, false syncs, frame
padding, independent ROM size encodings, truncation and overflow.

In a separate Linux smoke check the scanner reported one structural
finding at offset zero matching each generated input's full byte count.

| Encoder | Input and output | Bytes |
| --- | --- | ---: |
| FFmpeg 7.1.5 | 1.2 s, 440 Hz sine, libopus, WebM written to a pipe | 11,813 |
| FFmpeg 7.1.5 | 1.2 s, 440 Hz sine, PCM s16le, Matroska written to a pipe | 106,735 |
| libmp3lame 3.100 | 1 s, 44.1 kHz stereo 440 Hz sine, free format, 400 kbit/s | 53,551 |

Recovering all three files from one image with 62 leading bytes and 256
bytes of fill after each sample, using 63-byte scan chunks, reproduced
each sample byte for byte.

These are observed sample sizes. Different encoder builds or metadata
can change them. The ROM tests use synthetic data.
