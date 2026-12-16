# Recover files split across multiple runs

Use fragment search on a **stable image** if unrelated blocks interrupt a file or later blocks appear out of order. Prefer the allocation chain from filesystem metadata when it survives. A successful carve cannot establish who owned each sector.

If you already know the exact ranges, [assemble them directly](guide.md#assemble-known-ranges). This also works when the pieces fall outside the automatic search windows.

Try a dry scan before writing to a new directory on another drive.

```sh
rescue --json scan disk.img --formats jpg,png,ogg,gz,zip --fragments
rescue recover disk.img --formats jpg,png --fragments --fragment-block-size 4096 -o /mnt/recovery/split
rescue verify /mnt/recovery/split
```

In Rust, set `Options.fragments = true`. The default is off. `Options.fragment_block_size` defaults to 512 bytes and accepts powers of two from 512 through 65,536. Choose the allocation unit if known. Smaller units allow more split positions but cover shorter physical distances.

## What the search does

The signature starts the first run. Every run except the final one must occupy a whole number of units. The next run can start ahead of or behind the previous run's end, within a maximum distance of 64 units. The effective radius shrinks as the search grows. The last run can have a partial block. The first run must be earliest on disk. No source bytes may be reused within one reconstruction.

All runs must lie inside the selected source range. In free-space mode they must also lie in the same free extent. The per-file and total output limits count logical file bytes only. Bytes between runs remain eligible for independent recovery. Embedded hits within a run follow the normal `embedded` option.

The engine usually starts with an ordinary contiguous probe. JPEG gets an additional entropy check because a marker walk can accept foreign bytes. If necessary, the engine tries one forward gap first. When that fails, it searches for multiple jumps and reordered runs. For PNG and Ogg it tries progressively more jumps in the damaged record until it can advance to the next one. It retains competing paths at that depth and follows them through subsequent records.

Each proposed file is read through a seekable mapping over the same read-only image. The ordinary format parser must accept the reconstructed stream. If two tested mappings pass, the engine declines both even when they would output identical bytes. A successful simpler reconstruction stops the search for more complex ones. The engine cannot rule out additional mappings outside the tested paths.

| Family | Evidence and scope |
| --- | --- |
| JPEG | One sequential 8-bit Huffman scan. The decoder checks quantization and coding tables, DC predictors, AC runs, restart sequence, padding, expected MCU count and EOI. It retries up to eight boundaries preceding an error. Each new run must let the decoder reach the next boundary or finish the file. Joins inside opaque application metadata are excluded. JPEG lacks a payload checksum. |
| PNG | The engine checks each damaged chunk's CRC. It validates the joined IDAT zlib stream, checksum, expected decompressed size, row filters and Adam7 pass layout. |
| Ogg | The engine checks damaged pages by CRC and requires a single stream with consistent serial number, sequence, continuation, checksums and end-of-stream. It does not decode the codec payload. |
| gzip | A single member with an intact header. The engine inflates the payload and checks CRC-32 and the expanded byte count. Multi-run search requires the header and the first five DEFLATE bytes in the first unit. |
| ZIP | The one-gap pass handles classic single-volume archives with a surviving central directory and unencrypted STORE or DEFLATE members. The multi-run pass handles one such member with an intact local header, known sizes and CRC, no data descriptor and an intact directory. Joins must be within the member payload or on its boundary. The finding retains the ZIP parser's structural classification. |

JPEG variants such as progressive images still receive the ordinary contiguous marker check. A supported JPEG that fails entropy validation can disappear from results when fragment search is enabled. A contiguous structural finding may still include damage. With partial recovery enabled, a truncated candidate can still produce an ordinary contiguous `.partial` file. The engine never joins partial or estimated files.

## Read the evidence

Reassembled files include `.fragmented` before the extension. Findings record the signature's absolute `offset`, logical `size` and all `fragments` in copy order. Each fragment gives an absolute byte `offset` and byte `size`. In the following example the reader copies a sector at 1024, jumps forward to 2560 and then returns to 1536 for the final 188 bytes.

```json
{
  "offset": 1024,
  "size": 1212,
  "fragments": [
    { "offset": 1024, "size": 512 },
    { "offset": 2560, "size": 512 },
    { "offset": 1536, "size": 188 }
  ]
}
```

Contiguous findings omit this array in JSON and use an empty vector in Rust. The classifier and SHA-256 computation see the joined bytes. Copying streams through a private temporary file. Cancelling during a copy discards the uncommitted file.

The summary reports `fragmented` for accepted files, `fragment_ambiguous` for multiple valid mappings, `fragment_limited` for exhausted work limits and `fragment_block_size` for the configured unit. A zero unit indicates a conventional scan. Verification checks output hashes, run sizes, overlaps, alignment, jump distances, source bounds and counts. Verification uses the local manifest and summary. It does not reread the source to prove that the listed offsets supplied the bytes. Protect those files separately and compare against a trusted independent digest whenever possible.

## Limits and cost

* A reconstruction has at most 128 runs. The search retains at most 256 pending paths. It attempts up to six jumps per damaged checksum record or archive payload. JPEG advances one jump per decoder error. Long files with a series of independently checked chunks can span many more than six gaps.
* For a given number of jumps, the engine narrows the distance to keep the sum of absolute jump distances within 64 units for that stage. It also estimates the number of possible layouts from the available split positions and destinations. It targets at most 65,536 combinations per depth when cached CRCs are available and uses a smaller work-dependent target for expensive decoder trials. The search can skip a depth altogether. Large records and widely separated pieces may be missed.
* The single-gap CRC search considers at most 16,384 split positions in one damaged record. The multi-run CRC cache covers up to 512 whole units after the initial prefix. A single stored DEFLATE block can use this optimization. Other DEFLATE streams use an 8–64 unit lookback for gzip or 8–256 for ZIP in the first pass. Multi-run compressed gzip search tries split positions within the first 24 units, with additional effort on the first eight. The one-gap ZIP end-record search covers the first 16 MiB plus the maximum gap.
* Speculative work has a separate budget of 128 MiB per candidate and 128 MiB plus 32 times the selected length across the run. Reads, expanded data and search operations consume this budget. Exhaustion discards an unfinished reconstruction and increments `fragment_limited`. Ordinary scanning continues subject to its own limits. The counter excludes paths outside the search windows.

This bounded search cannot restore overwritten bytes or guarantee the original allocation order. A join can pass every check and still be wrong. Restrict formats and the source range to focus the search while keeping all likely runs in range.
