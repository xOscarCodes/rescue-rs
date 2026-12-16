# Recovery and verification benchmark

Rescue 0.2.0 at `69372c8` recovered all 32 PNGs byte for byte in every trial on the noise image. The sparse image produced no findings. The default scanner considered 53,372 candidate offsets in noise and wrote 8,408,448 bytes. Neither image produced extra files.

| Input | Workers | Median MiB/s | Range in MiB/s | Peak RSS in KiB |
|---|---:|---:|---:|---:|
| Sparse zeros | 1 | 162.54 | 148.02–175.65 | 5,392 |
| Sparse zeros | 4 | 525.04 | 347.45–674.35 | 11,500 |
| Noise with PNGs | 1 | 98.23 | 96.40–121.35 | 5,448 |
| Noise with PNGs | 4 | 144.90 | 117.69–315.35 | 11,656 |

These [20 measurements](benchmark.csv) came from a shared x86-64 Linux VM with a four-CPU quota, 16 GiB of memory, OverlayFS and Rust 1.100.1. Other builds competed for CPU time. Both images fit in the page cache, and sparse reads can avoid physical I/O. These numbers cannot predict physical disk speed, recovery rates on damaged media or the speedup from adding workers on an idle machine.

## Reproduce the run

```sh
cargo run --locked --release --example benchmark > runs.csv
```

Set `TMPDIR` to choose the filesystem for both input and recovered files. The [example](../examples/benchmark.rs) uses default recovery options except for the worker count. It scans 256 MiB of sparse zeros and then 256 MiB of deterministic pseudorandom data containing 32 distinct PNGs. Each PNG starts three bytes before a 2 MiB chunk boundary. Extended search, fragment recovery, free-space filtering and classification are disabled.

Each configuration gets one warmup and five timed runs, each in a new process. Worker order alternates. Throughput divides the image size by elapsed time for recovery and verification, including writes, synchronization and SHA-256 checks. Peak RSS is the largest Linux `VmHWM` reading for the five trials, taken after verification. Fixture generation and separate checks of file counts, offsets, integrity labels and exact bytes are outside the timer.

The noise fixture previously triggered a spurious 1,858,210-byte BPG result at offset 64,209,673. The header declared reserved color space 9. A [regression test](../src/translated/tests.rs) covers that header and the [BPG color-space rules](https://bellard.org/bpg/bpg_spec.txt). Further false positives are possible on other inputs.
