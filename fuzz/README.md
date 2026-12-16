# Synthetic image fuzzing

Run the deterministic regression suite from the repository root with a stable toolchain.

```sh
cargo test --locked --no-default-features --test robustness
```

The optional `image` target uses libFuzzer and a separate Cargo workspace. On a supported platform with a C++ compiler, run the following from the same directory.

```sh
rustup toolchain install nightly --profile minimal
cargo install cargo-fuzz --locked
python3 fuzz/seed_fragments.py
cargo +nightly fuzz run --codegen-units 16 image -- \
  -runs=12000 -seed=326493 -max_len=4096 -len_control=0 -timeout=10 \
  -dict="$PWD/fuzz/signatures.dict"
```

The seed generator creates two three-run PNG images with forward and reordered file pieces. The target checks every recovered run for bounds, non-reuse, alignment and jump distance.

Aligned cases alternate between a direct fragment pass and whole-block salvage checks. The target writes each generated input to a fresh temporary image, runs a single-worker dry scan with partial, extended, fragment and embedded recovery enabled, and checks the reported extents, order, totals and unchanged input bytes. For inputs at least 512 bytes long it also inspects the partition table and exercises filesystem listing, free-space ranges and deleted FAT root entries. Inputs above 32 KiB are skipped. The command above caps the smoke run at 4 KiB per input.

Use synthetic data only. The corpus and failure artifacts persist under `fuzz/` and are ignored by Git. The same seed can produce different cases if the compiler, starting corpus or library changes. To replay a saved case use `cargo +nightly fuzz run image path/to/artifact`.
