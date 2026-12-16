# Python cache files and legacy application formats

## CPython bytecode

The `pyc` parser measures one top-level marshaled code object after the cache header. It reads the records directly in Rust. It never imports a recovered module, loads it into Python, interprets opcodes or executes recovered content.

For newer cache signatures, use extended scanning.

```sh
rescue scan disk.img --extended --formats pyc
```

The parser recognizes selected CPython release magic numbers from 1.5 through 3.14. It uses the magic number to choose an 8-, 12- or 16-byte header and the code object layout. From Python 3.7 onward it accepts timestamp, unchecked-hash and checked-hash headers. Without the original source file it cannot verify the stored hash or timestamp.

Checks include field types, argument and local counts, bytecode length, nested constants, backward references, line tables and the exception table introduced in Python 3.11. The parser skips string and bytecode payloads by length. It limits each candidate to 256 MiB, 500,000 objects and 64 nesting levels. Unknown magics, forward references, cyclic references and unsupported layouts cannot produce a structural result. Other Python implementations and prerelease versions can use different encodings.

**Structural recovery does not establish that a module is safe or runnable.** Keep recovered code separate from Python import paths.

## Legacy applications

- `prc` checks Palm OS application resource tables with up to 8,192 strictly increasing offsets. A resource start alone cannot establish the final length. The parser accepts a final `tSTR`, `tAIN` or `tver` string with a terminator within 64 KiB.
- `exe` adds Windows 16-bit NE images with conventional table ordering and at most 4,096 segments. The parser tracks stored segments, relocations, resource spans and the nonresident name table. Iterated segments and OS/2 images are unsupported. Overlays beyond the referenced bytes can be omitted. The existing PE parser is independent.

## Validation

```sh
cargo test --locked --no-default-features --lib boundaries::bytecode
# Optional compiler fixture with CPython 3.7 through 3.14 on PATH as python3
cargo test --locked --no-default-features --lib boundaries::bytecode -- --ignored
```

The regular suite uses generated records and a checked-hash CPython 3.12 fixture. The optional test compiles a fixed source file in a temporary directory in all three invalidation modes. It never runs the compiled module. During development, exact lengths were also checked against 85 installed CPython 3.12 and 156 CPython 3.13 standard-library cache files. The other layouts were tested with constructed records.
