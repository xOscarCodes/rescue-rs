# Recovery and verification benchmark

## Rescue 0.6.0

The [80 measurements](benchmark-0.6.csv) compare the Rust scanner from [`5069bee`](https://github.com/xOscarCodes/rescue-rs/commit/5069bee60873735d08ea5b880dfd55d365980a86) with the 0.4.0 baseline. The shared Linux VM was also compiling other targets. The four-worker median on noise was 1.72 times the single-worker median. Every noisy trial recovered and verified the 32 known PNGs from 53,372 candidate starts. Every sparse trial reported zero candidates. Workers ran in alternating order, with ten timed runs per configuration and version.

| 256 MiB input | Workers | 0.4.0 median MiB/s | 0.6.0 median MiB/s | 0.6.0 range in MiB/s | 0.6.0 peak RSS in KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| Noise and PNGs | 1 | 892.95 | 939.33 | 686.50–1,105.41 | 9,380 |
| Noise and PNGs | 4 | 1,567.27 | 1,613.22 | 1,321.73–2,000.87 | 15,556 |
| Sparse zeros | 1 | 10,160.31 | 9,148.47 | 5,238.43–10,823.61 | 9,116 |
| Sparse zeros | 4 | 11,680.66 | 11,753.13 | 1,572.75–12,819.15 | 15,228 |

These are cached, synthetic workloads for default scanning plus manifest verification. They do not estimate physical device throughput, multi-fragment search cost or I/O retries.

## Rescue 0.5.0

The final comparison at `39c63e6` covered [80 trials](benchmark-0.5.csv) with the same paired order, dataset and worker counts as the earlier comparison below. All noisy inputs yielded 32 byte-exact PNGs from 53,372 candidates. The sparse runs had no candidates or files. Recovery and verification together reached a median of 1,769.12 MiB/s on noise with four workers, 1.70 times the single-worker result. The sparse four-worker median was 10.3% lower than the paired 0.4.0 result. Results varied across repeated trials on the shared Linux VM.

| 256 MiB input | Workers | 0.4.0 median MiB/s | 0.5.0 median MiB/s | 0.5.0 range in MiB/s | 0.5.0 peak RSS in KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| Noise and PNGs | 1 | 870.60 | 1,038.68 | 867.11–1,145.17 | 9,388 |
| Noise and PNGs | 4 | 1,493.07 | 1,769.12 | 1,392.85–2,172.35 | 15,384 |
| Sparse zeros | 1 | 9,489.07 | 9,542.72 | 1,622.44–10,639.54 | 9,032 |
| Sparse zeros | 4 | 11,742.18 | 10,538.05 | 5,667.11–12,625.65 | 15,292 |

### Earlier comparison

At the earlier revision `ea4a6f2` the benchmark recovered and verified all 32 PNGs on every noisy image. Each trial processed 53,372 candidates and wrote 8,408,448 bytes. The sparse image produced zero candidates and files. The comparison used the release-profile benchmark executable from 0.4.0, then 0.5.0 twice, then 0.4.0 again. The [first 80 measurements](benchmark-0.5-initial.csv) include ten trials per version, input and worker count.

| 256 MiB input | Workers | 0.4.0 median MiB/s | 0.5.0 median MiB/s | 0.5.0 range in MiB/s | 0.5.0 peak RSS in KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| Noise and PNGs | 1 | 733.13 | 774.68 | 572.92–944.85 | 9,220 |
| Noise and PNGs | 4 | 1,297.86 | 1,358.62 | 728.24–1,645.73 | 15,404 |
| Sparse zeros | 1 | 8,507.39 | 7,242.01 | 2,848.51–8,415.37 | 9,072 |
| Sparse zeros | 4 | 8,813.47 | 7,634.34 | 5,026.42–9,668.41 | 15,148 |

With four workers the 0.5.0 median on noise was 1.75 times the single-worker median. Both noise medians increased slightly compared with the paired 0.4.0 run. Both sparse medians fell by 13–15%. Each input fit in the page cache of a shared Linux VM. Scheduling and memory traffic can affect these results. The benchmark measures ordinary recovery and verification. It excludes device acquisition, damaged media and the opt-in fragment search.

## Rescue 0.4.0

At commit `8c0bac4`, all ten noise trials recovered the 32 PNGs byte for byte. Each scan examined 53,372 candidates and wrote 8,408,448 bytes. The sparse image yielded no candidates or files. These counts match 0.3.0. The [20 measurements](benchmark-0.4.csv) use the same benchmark and fixtures as 0.3.0.

| 256 MiB input | Workers | Median MiB/s | Range in MiB/s | Maximum RSS in KiB | Median throughput vs. 0.3.0 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Noise and PNGs | 1 | 706.16 | 405.87–963.67 | 9,212 | −21.6% |
| Noise and PNGs | 4 | 1,381.65 | 881.03–1,650.30 | 15,452 | +0.4% |
| Sparse zeros | 1 | 7,916.97 | 7,041.27–8,593.39 | 9,020 | −16.8% |
| Sparse zeros | 4 | 9,107.90 | 7,961.69–9,771.63 | 15,224 | −15.1% |

Four workers delivered 1.96 times the median throughput of one worker on noise in this run. The single-worker trials varied from 406 to 964 MiB/s. Other jobs shared the x86-64 Linux VM (four-CPU quota, 16 GiB RAM, OverlayFS, Rust 1.100.1). The two versions ran at different times, so these differences include scheduling and load effects. Both images fit in the page cache, and sparse reads can avoid physical I/O.

### Repeat measurements

A standalone repeat of the same 0.4.0 executable yielded noise medians of 550.60 MiB/s with one worker and 554.98 MiB/s with four. To check how much the build and timing matter, we compiled both revisions with the same toolchain and ran four more complete sweeps in the order 0.3, 0.4, 0.4, 0.3. Each cell below combines ten measurements. Every comparison retrieved 32 exact PNGs on noise and produced no sparse-image findings.

| Input | Workers | 0.3.0 median MiB/s | 0.4.0 median MiB/s |
| --- | ---: | ---: | ---: |
| Noise and PNGs | 1 | 746.62 | 603.37 |
| Noise and PNGs | 4 | 1,303.18 | 952.61 |
| Sparse zeros | 1 | 8,609.43 | 8,206.28 |
| Sparse zeros | 4 | 10,005.38 | 8,662.41 |

The [raw data](benchmark-paired.csv) records the standalone repeat as sequence 0 and the four subsequent sweeps as sequences 1 through 4. The paired runs were slower on 0.4.0 for both worker counts. This is a possible throughput regression. The workload includes new recovery descriptors and additional validation. The VM was shared during these runs, so the measurements cannot isolate the cost of those changes.

## Rescue 0.3.0

At commit `0645ba0`, all ten noise trials recovered the 32 PNGs byte for byte, with 53,372 candidates per scan. There were no findings in the sparse image. The table shows median throughput from the [20 measurements](benchmark-0.3.csv). It covers the default format catalog, output writes and verification. The images fit in memory, so these numbers describe the cached test workload. Sparse zero reads can be especially fast.

| 256 MiB input | Workers | Median MiB/s | Range in MiB/s | Maximum RSS in KiB |
| --- | ---: | ---: | ---: | ---: |
| Noise and PNGs | 1 | 900.63 | 860.74–955.27 | 8,964 |
| Noise and PNGs | 4 | 1,375.52 | 900.41–1,592.24 | 15,224 |
| Sparse zeros | 1 | 9,517.68 | 8,734.32–11,116.57 | 8,688 |
| Sparse zeros | 4 | 10,728.47 | 9,039.20–12,442.32 | 14,968 |

## Earlier scanner comparison

Both Rescue 0.2.0 builds recovered all 32 PNGs byte for byte in every noise trial. Each scan considered 53,372 candidate offsets and wrote 8,408,448 bytes. Neither build reported any findings on sparse zeros.

| Input | Workers | Baseline MiB/s | Optimized MiB/s | Optimized range in MiB/s | Peak RSS in KiB, baseline → optimized |
|---|---:|---:|---:|---:|---:|
| Sparse zeros | 1 | 161.55 | 4,253.31 | 3,120.27–7,216.57 | 5,856 → 8,724 |
| Sparse zeros | 4 | 238.99 | 2,895.26 | 2,414.89–4,806.97 | 12,056 → 15,052 |
| Noise with PNGs | 1 | 67.46 | 372.79 | 291.41–569.82 | 5,816 → 8,896 |
| Noise with PNGs | 4 | 117.55 | 512.07 | 226.85–757.34 | 12,208 → 15,324 |

Throughput columns give medians of five runs. The [40 measurements](benchmark.csv) compare baseline `07b9d7e` with optimized `e719515` (the scanner change integrated as `004dd92` on the release branch). These measurements precede the final build. The updated scanner checks two-byte prefixes, falls back to Aho-Corasick on dense matches and serves format probes from the scan buffer where possible. It can skip byte searches on all-zero buffers when every byte-search signature requires a nonzero byte. It still checks aligned signatures. Larger search tables increased peak memory by about 3 MiB.

The builds ran separately on a shared x86-64 Linux VM with a four-CPU quota, 16 GiB of memory, OverlayFS and Rust 1.100.1. Competing builds and scheduling varied between runs. Both images fit in the page cache, and sparse reads can avoid physical I/O. The observed differences include those effects. These results cannot predict physical disk speed, recovery rates on damaged media or scaling on an idle machine.

## Reproduce the run

Run the following command at each revision. The combined CSV adds a revision column to the example output.

```sh
cargo run --locked --release --example benchmark > runs.csv
```

Set `TMPDIR` to choose the filesystem for both input and recovered files. The [example](../examples/benchmark.rs) uses default recovery options except for the worker count. It scans 256 MiB of sparse zeros and then 256 MiB of deterministic pseudorandom data containing 32 distinct PNGs. Each PNG starts three bytes before a 2 MiB chunk boundary. Extended search, fragment recovery, free-space filtering and classification are disabled.

Each configuration gets one warmup and five timed runs, each in a new process. Worker order alternates. Throughput divides the image size by elapsed time for recovery and verification, including writes, synchronization and SHA-256 checks. Peak RSS is the largest Linux `VmHWM` reading for the five trials, taken after verification. Fixture generation and separate checks of file counts, offsets, integrity labels and exact bytes are outside the timer.

The noise fixture previously triggered a spurious 1,858,210-byte BPG result at offset 64,209,673. The header declared reserved color space 9. A [regression test](../src/translated/tests.rs) covers that header and the [BPG color-space rules](https://bellard.org/bpg/bpg_spec.txt). Further false positives are possible on other inputs.
