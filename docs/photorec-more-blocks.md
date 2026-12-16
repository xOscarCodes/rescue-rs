# Additional PhotoRec block estimates

With `options,paranoid_no`, PhotoRec skips the final file check. The 96
selectors below extend the [38 previously covered families](photorec-blocks.md).
For example, to search a raw image for Windows event logs and shortcuts
on a 4 KiB grid, run

```sh
rescue recover disk.img -o recovered --photorec-cmd \
  'partition_none,fileopt,everything,disable,evt,enable,evtx,enable,lnk,enable,options,paranoid_no,blocksize,4096,wholespace,search'
```

The reported integrity is `Estimated`. Each output name includes
`.estimated.`. A file may end early or include unrelated bytes. Verify
copies independently. Ordinary scans, identification and validated
fragment searches keep their existing checks.

## Choosing the last block

Every handler checks a built-in registration at its required offset and
applies the corresponding PhotoRec header checks. A candidate can stop
sooner at another accepted header, the end of a free run or a configured
limit. Rust copies only bytes inside the selected range, up to the
per-file limit and the 16 MiB estimate cap. DAT and DPX have smaller
family limits of 2 MiB and 10 MiB respectively.

| Selectors | Rule when no other boundary intervenes |
| --- | --- |
| `gct`, `key`, `plr`, `xsv` | Block containing the fixed end. The four lengths are 2416, 32, 1856 and 202772 bytes respectively |
| `1cd`, `3ds`, `aseprite`, `bin`, `chm`, `d2s`, `dex`, `dpx`, `dst`, `evtx`, `fit`, `flp`, `fm`, `fxp`, `gi`, `icc`, `icns`, `ifo`, `itu`, `journal`, `lnk`, `lxo`, `mdp`, `mrw`, `msa`, `myo`, `one`, `pa`, `pf`, `pfx`, `psf`, `ra`, `rx2`, `shp`, `stl`, `studio`, `veg`, `wim`, `wmf`, `woff`, `wtv`, `xpt` | Block containing the end computed from sizes, counts or offsets |
| `arj`, `asf`, `dat`, `h5`, `hdr`, `mb`, `pst`, `vdi`, `wpd` | Declared end for layouts with a size callback. Other layouts run to the next header |
| `als`, `ape`, `asm`, `bkf`, `cwk`, `drw`, `e01`, `frm`, `gp2`, `gp5`, `hr9`, `lso`, `mfa`, `mfg`, `mobi`, `mus`, `njx`, `pcx`, `prt`, `pzf`, `raf`, `rm`, `TiVo`, `tph`, `vfb`, `vmg`, `wad`, `wee` | Next header after applicable header and minimum-size checks |
| `amr`, `caf`, `wv` | Follow AMR frames, Core Audio chunks or WavPack blocks and metadata |
| `ab`, `abr`, `blend`, `emf`, `evt`, `oci`, `psp` | Walk records to a stop condition. Older Paint Shop Pro versions run to the next header. Invalid EMF record sizes discard the candidate |
| `axp`, `dxf`, `ps` | First recognized streaming end marker. Encapsulated PostScript runs to the next header |

A declared size can exceed the available data. The last partial block is
never padded. An accepted start can end a previous estimate even if a later
streaming error discards the new candidate. The Rust scanner defers record
checks until it knows the next accepted start and rechecks minimum sizes on
that shorter view. A WAD directory offset, for example, must fit in the
remaining bytes.

The [pinned scanner](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/psearchn.c)
can clear its previous block after saving a file. When a new header closes
that file, this also affects markers and records that straddle the new
file's first two blocks. The mixed-image test covers DXF with and without
that reset. A DXF marker ending exactly on a block edge also escapes the
C callback because it looks back just three bytes.

## Compatibility limits

* Header inspection is bounded to 64 KiB. A competing header or a short
  selected range can remove bytes needed by the header callback. The Rust
  3DS trigger requires two additional zero bytes beyond the C registration.
* The safe output writer keeps a single suffix. DINO tickets use `.bin`,
  and segment numbers above 2199 use `.E01XXXXX` without the C underscore.
  The comparison checks suffixes and content. It does not test PhotoRec's
  optional metadata-based renaming.
* Embedded signatures, same-family suppression such as nested MYO headers,
  and backtracking can produce different starts. Passing the synthetic
  cases does not establish parity for all inputs.

## Reproducing the comparison

The [mixed-image fixture](../tests/photorec_more_blocks.rs) combines 188
cases using the checked-in registration inventory and independently
specified header fields and expected lengths. It checks all 140 accepted
files and 48 rejected cases on power-of-two grids from 512 through 65536
bytes. It verifies Rust start offsets, estimate labels, suffixes, bytes
and source preservation. The optional comparison repeats the suffix and
byte checks against the [pinned build](comparison/versions.json). Set
`REFERENCE_BIN` to its executable directory before the second command.

```sh
cargo test --locked --test photorec_more_blocks
cargo test --locked --test photorec_more_blocks -- --ignored
cargo test --locked --lib compat::paranoid_no
```
