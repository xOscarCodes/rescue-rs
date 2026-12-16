# Linux dump archives (`dump`)

The structural probe supports single-volume, uncompressed little-endian
Linux dump archives with magic 60012 and a declared tape record size.
It verifies the wrapping sum of all 256 little-endian words in each
control block (84446), the dump dates, volume, logical block number
and record size. It requires both inode maps and at least one inode.
For file data and continuation records the probe decodes the address
list, skipping stored blocks and accounting for sparse runs. It reads
neither map contents nor file data.

The first `TS_END` starts a series of checksummed end blocks extending
through the next record boundary. The probe requires all of them, even
when they occupy a whole extra record. The reported size includes those
blocks. It reads up to 32,768 control blocks (32 MiB) within PhotoRec's
8 GiB minus one byte limit for Unix dump. Unsupported layouts, missing
end blocks, inconsistent headers, and larger archives retain their
previous estimate. The separate PostgreSQL `PGDMP` signature under the
same extension also retains its estimate.

Run `cargo test --lib boundaries::dump`. The probe was also checked
against Linux dump 0.4b49 on a generated ext2 image containing a sparse
file, with record sizes of 7, 10, 13 and 32 blocks. For the layout see
[Linux dump 0.4b49 sources](https://deb.debian.org/debian/pool/main/d/dump/dump_0.4b49.orig.tar.gz),
especially `compat/include/protocols/dumprestore.h`,
`compat/lib/dumprestore.c`, `dump/traverse.c` and `dump/main.c`.
