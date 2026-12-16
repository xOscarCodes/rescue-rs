# Recover a file split into two runs

Use fragment search when carving a **stable raw image** and you suspect that unrelated blocks separate the beginning and end of a file. If a filesystem still records the file's allocation chain, use that information first. A successful carve cannot establish who owned each sector.

Try a dry scan before writing to a new directory on another drive.

```sh
rescue --json scan disk.img --formats jpg,png,ogg,gz,zip --fragments
rescue recover disk.img --formats jpg,png --fragments --fragment-block-size 4096 -o /mnt/recovery/split
rescue verify /mnt/recovery/split
```

In the Rust library, set `Options.fragments = true`. The default is off. `Options.fragment_block_size` defaults to 512 bytes and accepts powers of two from 512 through 65,536. Choose the allocation unit if known. A smaller unit permits more possible split positions and covers a shorter physical gap.

## What the search does

The first run must contain a whole number of units measured from the file signature. The second run must start **1–64 units** after the first run ends. Its final block may be short. Both runs must lie inside the selected source range. The per-file and total output limits count recovered bytes only. The intervening bytes remain eligible for independent recovery. Embedded hits in either run follow the normal `embedded` option.

The engine usually tries reassembly after an ordinary contiguous probe fails. JPEG gets an additional entropy check because a marker walk alone can accept foreign bytes. Each proposed join is read as a seekable stream over the same read-only image. The ordinary format parser must accept the reconstructed stream. If two tested mappings pass, the engine declines both even when they would output identical bytes.

| Family | Additional evidence and search scope |
| --- | --- |
| JPEG | One sequential 8-bit Huffman scan. The decoder checks quantization and coding tables, DC predictors, AC runs, restart sequence, padding, expected MCU count and EOI. It retries up to eight block boundaries preceding a decoding error. It avoids joining inside opaque application metadata. This is structural evidence. JPEG lacks a payload checksum. |
| PNG | The search targets the first damaged chunk. It checks chunk CRCs, the joined IDAT zlib stream and its checksum, expected decompressed size, row filter codes and Adam7 pass layout. |
| Ogg | The search targets the first page with a bad header or CRC. The resulting stream must pass the single-stream page checks for serial number, sequence, continuation, checksums and end-of-stream. The codec payload is not decoded. |
| gzip | A single member with an intact header. The engine inflates the payload and checks CRC-32 and the expanded byte count. |
| ZIP | A classic single-volume archive with a surviving central directory and a join in a member payload or at its boundary. The directory supplies the gap width. All entries must use unencrypted STORE or DEFLATE. The ordinary directory, local record and member CRC checks must pass. The finding retains the ZIP parser's structural classification. |

JPEG variants such as progressive images still receive the ordinary contiguous marker check. A supported JPEG that fails entropy validation can disappear from results when fragment search is enabled. A contiguous structural finding may still include damage. With partial recovery enabled, a truncated candidate can still produce an ordinary contiguous `.partial` file. The engine never joins partial or estimated files.

## Read the evidence

Reassembled files include `.fragmented` before the extension. A finding records the signature's absolute `offset`, logical `size` and two `fragments` in copy order. Each fragment has an absolute byte `offset` and byte `size`. For example, the following fields describe a 700-byte file split after its first sector. The skipped sector occupies bytes 1536 through 2047.

```json
{
  "offset": 1024,
  "size": 700,
  "fragments": [
    { "offset": 1024, "size": 512 },
    { "offset": 2048, "size": 188 }
  ]
}
```

Contiguous findings omit this array in JSON and use an empty vector in Rust. The classifier and SHA-256 computation see the joined bytes. Copying streams through a private temporary file. Cancelling during a copy discards the uncommitted file.

The summary includes `fragmented` for accepted joins, `fragment_ambiguous` for multiple valid mappings, `fragment_limited` for work limits and `fragment_block_size` for the configured unit. A zero unit indicates a conventional scan. Verification checks the output hashes, ordering, run sizes, alignment, gap width, source range and counts. It uses the local manifest and summary. Protect those files separately and compare against a trusted independent digest whenever possible.

## Limits and cost

This search handles one forward gap. It cannot recover overwritten sectors, reorder fragments, infer an arbitrary allocation chain or guarantee a unique reconstruction outside its search window. A join can pass every check and still be wrong.

The CRC search considers at most 16,384 split positions within one damaged record. A single stored DEFLATE block can use the same CRC search. Other DEFLATE streams use a work-dependent lookback of 8–64 units for gzip or 8–256 for ZIP. The ZIP end-record search covers the first 16 MiB plus the maximum gap. Large records and corruption far from the first detectable error can therefore be missed.

Speculative work has a separate budget of 128 MiB per candidate and 128 MiB plus 32 times the selected length across the run. It charges reads, expanded data and search operations. Exhausting this budget discards an unfinished reconstruction and increments `fragment_limited`. Ordinary scanning continues subject to its own limits. The counter does not measure files outside the supported search windows. Restrict the selected formats or source range to focus the search. Keep both runs in range.
