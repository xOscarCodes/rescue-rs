# PhotoRec format inventory

Use the [key index](#key-index) to choose filters for `scan` and `recover`.
One key can cover several output suffixes. For example, `riff` includes WAV,
AVI and WebP, and `zip` includes DOCX, XLSX and PPTX. For ordinary XML use
`fasttxt`. The `xml` key selects a Symantec encrypted container.

```sh
rescue formats
rescue scan disk.img --formats jpg,png,zip
rescue formats --extended
rescue scan disk.img --extended --formats txt,fasttxt
```

## How Rescue finds the end

| Scan mode | Boundary only | Mixed | Estimate only | Total keys |
| --- | ---: | ---: | ---: | ---: |
| Default | 178 | 0 | 0 | 178 |
| With `--extended` | 182 | 67 | 98 | 347 |

- **Boundary** uses format evidence such as a fixed size, length, record sequence, footer or checksum. Valid lengths can describe damaged content. A record walk can end at a valid prefix or join adjacent streams.
- **Mixed** uses a boundary for some variants and estimates others. Built-in estimates require `--extended`. Check the `integrity` of each finding. The CLI’s `structured` flag is true for 187 keys in the extended catalog and cannot distinguish every mixed case.
- **Estimate** relies on a header and sometimes secondary checks. Rescue usually caps estimates at 16 MiB, with format-specific exceptions. It can shorten estimates at a later accepted start, the selected range or another limit. Expect false positives, truncated files and unrelated trailing bytes.

`--extended` adds 169 keys and can change the variants accepted under a default key.
`--partial` separately retains some candidates when a parser runs out of bytes.
The counts exclude partial results, user signatures and [fragment searches](fragments.md).
The [recovery guide](guide.md#tune-carving) covers scan limits and output verification.

## Comparison with PhotoRec

The [upstream list](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_list.c)
at `1656893508ab347212b9694e3fef40e6c26c3be4` has 353 hints, including the runtime `sig` loader.
The [registration data](../src/signatures.json) covers the other 352 hints with
790 rows and 414 distinct source and callback pairs. Repeated signatures for
a single reader count separately. For example, `txt` accounts for 167 rows.

Of these, 782 rows belong to 346 recovery hints. They map to 342 keys.
Four keys each combine two upstream hints (`db`, `drw`, `dump`, `sit`).
Rescue also exposes `aac`, `jp2`, `qoi`, `rtf`, `tga` as separate selectors. Some overlap
existing families, such as `rtf` with `fasttxt` and `jp2` with `mov` in PhotoRec.
Upstream enables a different set by default. Its opt-in recovery hints map to
`dbf`, `dovecot`, `dta`, `ext2`, `fat`, `fds`, `gsm`, `http`, `mdat`, `msa`, `nes`, `ts`. Of these, Rescue enables `ts` by default.

### Upstream end checks

For 93 of the 98 estimate-only keys, PhotoRec’s registered
headers assign neither a data check nor a final file check. Some still
set minimum sizes. For `bfa`, `dovecot`, `fp7`, `snz`, `win`, PhotoRec assigns checks
that can validate a prefix, impose bounds or stop on a heuristic.
The [callback inventory](callbacks.md) compares the evidence for each header,
including mixed families and variants sharing the same C source.

### Search patterns

Each PhotoRec registration is counted once per mode. The comparison uses
the **same key and offset** for identical and prefix matches. A shorter Rust prefix
can start more probes, while a longer one can miss variants. Even identical starts
can have different validation, size limits, naming, timestamps and recovery results.

| Rust search trigger for a PhotoRec registration | Default | With `--extended` |
| --- | ---: | ---: |
| Same bytes and offset | 195 | 755 |
| Shorter prefix | 21 | 21 |
| Longer prefix | 7 | 5 |
| Different start or missing pattern | 37 | 1 |
| Key disabled | 522 | 0 |
| Non-recovery hint | 8 | 8 |
| **Total** | **790** | **790** |

Shorter prefixes in extended mode occur under `caf`, `exr`, `flac`, `ico`, `mid`, `pdf`, `pnm`, `rm`, `tar`.

Longer prefixes in extended mode occur under `3ds`, `ab`, `cab`, `ogg`, `ttf`.

QuickBooks QBW has the only relocated trigger in extended mode.
Rust starts from `MAUI` at byte 96
and checks the value at byte 4. PhotoRec checks them in the opposite order.
TrueType adds a table count and search parameters to the five-byte prefix.
One-byte built-in patterns and selected weak signatures only match on 512-byte
boundaries relative to the scan range. See the [scanner](../src/engine.rs).

### Additional variants

The extended scanner also checks 12 additional [CPython cache signatures](bytecode.md)
and reports them only after parsing a complete code object. An additional
[Terraria world](save-ends.md) signature covers the newer version byte.
See [Linux dump](dump-ends.md), [technical formats](technical.md), [SQL Server](database-ends.md),
[Windows resources](resource-ends.md), [AVCHD](disc-ends.md), [archive](archive-more.md),
[image](image-ends.md), [document](document-ends.md) and [volume](volume-ends.md)
notes for the additional structural checks on mixed families.

[Additional variants](../src/variants.rs) use 39 extended triggers under
`dat`, `drw`, `m2ts`, `mb`, `mp4`, `mpg`, `ogg`, `pcx`, `png`, `pnm`, `pst`, `qbb`, `riff`, `ts`, `zip`. In particular, `drw` uses the Pro/ENGINEER
footer by default. Designer DRW, Windows Address Book, Maya MPLE, Sybase QBW and
the extra DAT variants have estimated ends in extended mode. Extended mode also
adds JNG and MNG, ASCII Netpbm, additional QuickTime starts, RIFX with `Egg!`,
single-page Ogg, additional PCX headers and the WinZip `PK00` prefix.

A standalone `mdat` can lack playback metadata. Estimates cannot recreate
original sizes reliably. See the [format notes](media.md) for reader limits.
This comparison does not execute the C callbacks or establish behavioral parity.

### Hints without a built-in recovery key

These 6 hints have `recover=0`. Their 8 registrations are excluded from carving.
The `dir` hint shares a label with the separate `fat` volume-image reader.

| PhotoRec ID | C extension | Rows | Purpose |
| --- | --- | ---: | --- |
| `ctg` | `ctg` | 1 | Canon catalog |
| `dir` | `fat` | 1 | FAT subdirectory |
| `dsc` | `dsc` | 1 | Nikon dsc |
| `ext2_sb` | `ext` | 2 | ext2/ext3/ext4 Superblock |
| `hfsp` | `hfsp` | 2 | HFS+/HFSX |
| `mft` | `mft` | 1 | NTFS MFT record |

The remaining `sig` entry loads user patterns. Use [`--signature-file`](guide.md#use-a-custom-signature)
for Rescue’s supported subset of the PhotoRec syntax. Custom rules yield estimates.

## Reproduce the inventory

Build the CLI from this tree and supply the TestDisk checkout listed in [NOTICE](../NOTICE).
The script uses Python 3.9 or later. It joins the C hint declarations to the
checked-in data by source and extension, checks the C source fingerprints
and compares both CLI catalogs. It reads search literals from the Rust source.
End classifications also use reviewed lists of handlers and mixed return paths
in [inventory.py](../tools/inventory.py). [callbacks.py](../tools/callbacks.py)
collects C assignments and supplies notes on the remaining estimates.

```sh
cargo build --locked
python3 -B tools/inventory.py /path/to/testdisk --check
python3 -B tools/inventory.py /path/to/testdisk --json > registrations.json
```

Omit `--check` to regenerate both inventories. Use `--rescue PATH` to select another
build of the same source. The JSON includes each registration’s C hint,
callback, offset, bytes and search comparison for both modes. `key_end`
describes the entire extended key, including any other variants. The
`upstream` object gives the header function, source location, helper names,
size field flags and data and file check assignments for each registration.

## Key index

**Extended** in the Mode column means `--extended` is required.
The End column describes all variants in extended mode and links to the
main reader or its notes. The PhotoRec column omits the `file_hint_` prefix.
Numbers in parentheses count upstream registrations. A dash denotes a
separate Rescue key without its own upstream hint.

| Key | Mode | End | PhotoRec ID (rows) | Family |
| --- | --- | --- | --- | --- |
| `1cd` | Default | [Boundary](translated.md) | `1cd` (1) | Russian Finance 1C:Enterprise 8 |
| `3dm` | Extended | [Mixed](../src/boundaries.rs) | `3dm` (1) | Rhino / openNURBS |
| `3ds` | Default | [Boundary](translated.md) | `3ds` (1) | 3d Studio |
| `7z` | Default | [Boundary](../src/formats/mod.rs) | `7z` (1) | 7-Zip archive |
| `a` | Default | [Boundary](translated.md) | `a` (1) | Unix Archive/Debian package |
| `aac` | Default | [Boundary](media.md) | — | AAC audio in ADTS frames |
| `ab` | Default | [Boundary](translated.md) | `addressbook` (1) | MAC Address Book |
| `abr` | Default | [Boundary](translated.md) | `abr` (1) | Adobe Brush |
| `acb` | Extended | [Mixed](../src/boundaries.rs) | `acb` (1) | Adobe Color Book |
| `accdb` | Extended | [Estimate](../src/headers.rs) | `accdb` (1) | Microsoft Access database |
| `ace` | Default | [Boundary](archive.md) | `ace` (1) | ACE archive |
| `ado` | Extended | [Estimate](technical.md) | `ado` (1) | Adobe Duotone Options |
| `afdesign` | Extended | [Estimate](technical.md) | `afdesign` (1) | Affinity Designer |
| `ahn` | Extended | [Estimate](technical.md) | `ahn` (1) | Ahnenblatt |
| `aif` | Default | [Boundary](../src/extra.rs) | `aif` (1) | AIFF audio and IFF images |
| `all` | Extended | [Estimate](../src/headers.rs) | `all` (1) | Cubase song (.all) |
| `als` | Default | [Boundary](translated.md) | `als` (1) | Ableton Live Sets |
| `amd` | Extended | [Estimate](technical.md) | `amd` (2) | AlphaCAM (amd/amt/atd/att) |
| `amr` | Default | [Boundary](media.md) | `amr` (1) | AMR and AMR-WB speech |
| `apa` | Extended | [Estimate](../src/headers.rs) | `apa` (1) | APA Style Helper |
| `ape` | Default | [Boundary](media.md) | `ape` (1) | Monkey's Audio |
| `apple` | Extended | [Mixed](../src/boundaries.rs) | `apple` (1) | AppleSingle/AppleDouble |
| `ari` | Extended | [Estimate](technical.md) | `ari` (1) | ARRI Raw Video |
| `arj` | Default | [Boundary](translated.md) | `arj` (1) | ARJ archive |
| `aseprite` | Default | [Boundary](translated.md) | `aseprite` (1) | LibreSprite/Aseprite .ase/.aseprite Files. |
| `asf` | Default | [Boundary](media.md) | `asf` (1) | Advanced Systems Format (WMV, WMA) |
| `asl` | Extended | [Mixed](../src/boundaries.rs) | `asl` (1) | Adobe Layer Style |
| `asm` | Default | [Boundary](translated.md) | `asm` (1) | Pro/ENGINEER Assembly |
| `atd` | Extended | [Estimate](../src/headers.rs) | `atd` (1) | Agelong Tree Database/Abs0luteDatabase |
| `au` | Default | [Boundary](../src/extra.rs) | `au` (1) | Sun/NeXT audio |
| `axp` | Default | [Boundary](translated.md) | `axp` (1) | Pinnacle Studio |
| `axx` | Default | [Boundary](archive.md) | `axx` (1) | AxCrypt |
| `bac` | Default | [Boundary](archive.md) | `bac` (1) | Bacula backup |
| `bdm` | Extended | [Mixed](../src/boundaries.rs) | `bdm` (2) | AVCHD index |
| `bfa` | Extended | [Estimate](archive.md) | `bfa` (1) | Blowfish Advanced CS |
| `bim` | Extended | [Estimate](../src/headers.rs) | `bim` (1) | Broadcast Interface Module |
| `bin` | Default | [Boundary](translated.md) | `bin` (1) | DINO |
| `binvox` | Extended | [Mixed](../src/boundaries.rs) | `binvox` (1) | Binvox Voxel File |
| `bkf` | Default | [Boundary](translated.md) | `bkf` (1) | MS Backup file |
| `blend` | Default | [Boundary](translated.md) | `blend` (1) | blender |
| `bmp` | Default | [Boundary](../src/formats/mod.rs) | `bmp` (1) | Windows bitmap |
| `bpg` | Default | [Boundary](translated.md) | `bpg` (1) | Better Portable Graphics image |
| `bvr` | Default | [Boundary](remain.md) | `bvr` (1) | Blue Iris DVR |
| `bz2` | Default | [Boundary](archive.md) | `bz2` (1) | bzip2 compressed data |
| `c4d` | Extended | [Estimate](../src/headers.rs) | `c4d` (1) | Cinema 4d |
| `cab` | Default | [Boundary](../src/extra.rs) | `cab` (1) | Microsoft Cabinet |
| `caf` | Default | [Boundary](media.md) | `caf` (1) | Apple Core Audio Format |
| `cam` | Extended | [Estimate](../src/headers.rs) | `cam` (1) | Casio QV Digital Camera Image |
| `catdrawing` | Extended | [Estimate](../src/headers.rs) | `catdrawing` (1) | CATIA |
| `cdt` | Extended | [Estimate](technical.md) | `cdt` (1) | cdl/cdt/cdd Concept Draw |
| `che` | Default | [Boundary](remain.md) | `che` (1) | Compucon EOS Design File |
| `chm` | Default | [Boundary](translated.md) | `chm` (1) | MS Windows HtmlHelp Data |
| `class` | Default | [Boundary](archive.md) | `class` (1) | Java Class |
| `clip` | Default | [Boundary](translated.md) | `clip` (1) | Clip Studio Paint |
| `comicdoc` | Extended | [Estimate](../src/headers.rs) | `cm` (1) | Comic Life |
| `cow` | Extended | [Mixed](../src/boundaries.rs) | `cow` (3) | Qemu Image |
| `cp` | Extended | [Mixed](../src/boundaries.rs) | `compress` (1) | MS compress file (SZDD) |
| `cpi` | Extended | [Mixed](../src/boundaries.rs) | `cpi` (1) | AVCHD Clip Information |
| `crw` | Default | [Boundary](remain.md) | `crw` (2) | Canon Raw picture |
| `csh` | Extended | [Mixed](../src/boundaries.rs) | `csh` (1) | Adobe Custom shapes |
| `cwk` | Default | [Boundary](translated.md) | `cwk` (1) | AppleWorks |
| `d2s` | Default | [Boundary](translated.md) | `d2s` (1) | Diablo II |
| `dad` | Default | [Boundary](remain.md) | `dad` (1) | Micae DVR |
| `dar` | Extended | [Estimate](technical.md) | `dar` (1) | dar archive |
| `dat` | Default | [Mixed](translated.md) | `dat` (4) | Internet Explorer cache, history and account data |
| `db` | Extended | [Mixed](../src/boundaries.rs) | `DB` (1), `berkeley` (4) | DB and little-endian Berkeley DB |
| `dbf` | Extended | [Boundary](textvol.md) | `dbf` (1) | dBASE III |
| `dbn` | Extended | [Estimate](technical.md) | `dbn` (1) | DriftBox |
| `dcm` | Extended | [Mixed](../src/boundaries.rs) | `dcm` (1) | Digital Imaging and Communications in Medicine (DICOM) |
| `ddf` | Extended | [Estimate](technical.md) | `ddf` (3) | Didson Data File |
| `dex` | Default | [Boundary](translated.md) | `dex` (1) | Dalvik |
| `diskimage` | Extended | [Estimate](../src/headers.rs) | `dim` (1) | SunPCI Disk Image |
| `djv` | Default | [Boundary](media.md) | `djv` (1) | DjVu document |
| `dmp` | Extended | [Estimate](technical.md) | `dmp` (1) | Oracle Dump (export) |
| `doc` | Default | [Boundary](media.md) | `doc` (1) | OLE compound documents (Word, Excel, PowerPoint) |
| `dovecot` | Extended | [Estimate](remain.md) | `dovecot` (1) | dovecot encrypted files |
| `dpx` | Default | [Boundary](media.md) | `dpx` (2) | Digital Picture Exchange |
| `drw` | Default | [Mixed](translated.md) | `drw` (1), `drw2` (1) | Pro/ENGINEER and Designer drawings |
| `ds2` | Extended | [Estimate](technical.md) | `ds2` (1) | Digital Speech Standard v2 |
| `dss` | Extended | [Estimate](technical.md) | `dss` (1) | Digital Speech Standard |
| `dsstore` | Extended | [Mixed](../src/boundaries.rs) | `ds_store` (1) | Apple Desktop Services Store |
| `dst` | Default | [Boundary](translated.md) | `dst` (1) | Tajima |
| `dta` | Extended | [Mixed](../src/boundaries.rs) | `dta` (2) | SPSS |
| `dump` | Extended | [Mixed](../src/boundaries.rs) | `dump` (2), `pgdump` (1) | Unix dump and PostgreSQL binary dump |
| `dv` | Default | [Boundary](remain.md) | `dv` (1) | DIF Digital Video |
| `dvi` | Extended | [Mixed](../src/boundaries.rs) | `dvi` (1) | TeX DVI |
| `dvr` | Extended | [Estimate](technical.md) | `dvr` (1) | RT60 |
| `dwg` | Extended | [Estimate](../src/headers.rs) | `dwg` (9) | AutoCAD |
| `dxf` | Default | [Boundary](translated.md) | `dxf` (4) | Drawing Interchange File |
| `e01` | Default | [Boundary](translated.md) | `e01` (1) | Encase |
| `ecryptfs` | Extended | [Mixed](textvol.md) | `ecryptfs` (1) | Encrypted file by eCryptfs |
| `edb` | Extended | [Estimate](technical.md) | `edb` (1) | Exchange Database |
| `elf` | Default | [Boundary](translated.md) | `elf` (4) | Executable and Linkable Format |
| `emf` | Default | [Boundary](translated.md) | `emf` (1) | Windows Enhanced MetaFile |
| `ess` | Extended | [Mixed](../src/boundaries.rs) | `ess` (1) | Skyrim Savegame |
| `evt` | Default | [Boundary](translated.md) | `evt` (1) | Windows Event Log |
| `evtx` | Default | [Boundary](translated.md) | `evtx` (1) | Microsoft Event Log |
| `exe` | Extended | [Mixed](../src/boundaries.rs) | `exe` (1) | MS Windows executable |
| `exr` | Default | [Boundary](media.md) | `exr` (1) | OpenEXR scanline image |
| `exs` | Extended | [Estimate](technical.md) | `exs` (1) | Apple Logic |
| `ext2` | Extended | [Boundary](textvol.md) | `ext2_fs` (1) | ext2/3/4 volume image |
| `fasttxt` | Extended | [Mixed](textvol.md) | `fasttxt` (95) | Text with named headers, including XML and RTF |
| `fat` | Extended | [Boundary](textvol.md) | `fat` (1) | FAT12/16/32 volume image |
| `fbf` | Extended | [Estimate](../src/headers.rs) | `fbf` (1) | SymBackup |
| `fbk` | Extended | [Estimate](../src/headers.rs) | `fbk` (1) | Microsoft Dynamics NAV (MS Navision) |
| `fbx` | Default | [Boundary](translated.md) | `fbx` (1) | Kaydara 3D file |
| `fcp` | Extended | [Estimate](../src/headers.rs) | `fcp` (1) | Final Cut Pro |
| `fcs` | Default | [Boundary](translated.md) | `fcs` (1) | Flow Cytometry Standard 3.0 |
| `fdb` | Extended | [Estimate](technical.md) | `fdb` (1) | Microsoft Dynamics NAV (MS Navision) |
| `fds` | Extended | [Boundary](translated.md) | `fds` (1) | fwNES Disk Image (with header) |
| `fh10` | Extended | [Estimate](../src/headers.rs) | `fh10` (1) | Macromedia Freehand 10 |
| `fh5` | Extended | [Mixed](remain.md) | `fh5` (1) | Macromedia Freehand 5 |
| `fit` | Default | [Boundary](translated.md) | `fit` (1) | Flexible & Interoperable Data Transfer / Garmin track file |
| `fits` | Default | [Boundary](remain.md) | `fits` (1) | Flexible Image Transport System |
| `flac` | Default | [Boundary](media.md) | `flac` (2) | Free Lossless Audio Codec |
| `flp` | Default | [Boundary](translated.md) | `flp` (1) | Fruity Loop |
| `flv` | Default | [Boundary](media.md) | `flv` (1) | Flash Video |
| `fm` | Default | [Boundary](translated.md) | `fm` (1) | Football Manager |
| `fob` | Extended | [Estimate](technical.md) | `fob` (7) | Microsoft Dynamics NAV (MS Navision) |
| `fos` | Extended | [Estimate](../src/headers.rs) | `fos` (1) | Fallout 4 Savegame |
| `fp5` | Extended | [Estimate](../src/headers.rs) | `fp5` (1) | File Maker Pro |
| `fp7` | Extended | [Estimate](remain.md) | `fp7` (1) | File Maker Pro |
| `freeway` | Extended | [Estimate](../src/headers.rs) | `freeway` (1) | Freeway 5 Pro |
| `frm` | Default | [Boundary](translated.md) | `frm` (1) | Pro/ENGINEER Drawing Form |
| `fs` | Default | [Boundary](translated.md) | `fs` (1) | Zope |
| `fwd` | Extended | [Estimate](../src/headers.rs) | `fwd` (1) | FRWD Sports Computer |
| `fxp` | Default | [Boundary](translated.md) | `fxp` (1) | FX Preset files |
| `gam` | Extended | [Estimate](../src/headers.rs) | `gam` (1) | Games Factory |
| `gct` | Default | [Boundary](translated.md) | `gct` (1) | XFI Electronic Fuel Injection Systems |
| `gho` | Extended | [Estimate](technical.md) | `gho` (1) | Ghost |
| `gi` | Default | [Boundary](translated.md) | `gi` (1) | Roxio Creator |
| `gif` | Default | [Boundary](../src/formats/mod.rs) | `gif` (2) | Graphics Interchange Format |
| `gm` | Extended | [Estimate](../src/headers.rs) | `gm6` (11) | Game Maker (4.3 - 8.1) |
| `gp2` | Default | [Boundary](translated.md) | `gp2` (1) | Gobe Productive Document |
| `gp5` | Default | [Boundary](translated.md) | `gp5` (1) | Guitar Pro 4 & 5 |
| `gpg` | Extended | [Mixed](archive.md) | `gpg` (5) | OpenPGP/GPG (Partial support) |
| `gpx` | Extended | [Mixed](../src/boundaries.rs) | `gpx` (1) | Guitar Pro 6 |
| `gsm` | Extended | [Boundary](textvol.md) | `gsm` (16) | Group Speciale Mobile GSM 06.10 |
| `gz` | Default | [Boundary](../src/formats/mod.rs) | `gz` (1) | gzip stream |
| `h5` | Default | [Boundary](translated.md) | `hdf5` (1) | Hierarchical Data Format 5 |
| `hdf` | Default | [Boundary](remain.md) | `hdf` (1) | Hierarchical Data Format 4 |
| `hdr` | Default | [Boundary](translated.md) | `hdr` (1) | InstallShield |
| `hds` | Extended | [Mixed](../src/boundaries.rs) | `hds` (1) | Parallels disk image |
| `hm` | Extended | [Estimate](../src/headers.rs) | `hm` (1) | HyperMesh, structural analysis software |
| `hr9` | Default | [Boundary](translated.md) | `hr9` (1) | Heredis - Genealogy |
| `http` | Extended | [Mixed](../src/boundaries.rs) | `http` (1) | HTTP Cache |
| `ibd` | Extended | [Mixed](../src/boundaries.rs) | `ibd` (1) | InnoDB database file |
| `icc` | Default | [Boundary](translated.md) | `icc` (1) | Color profiles |
| `icns` | Default | [Boundary](media.md) | `icns` (1) | Apple icon family |
| `ico` | Default | [Boundary](../src/extra.rs) | `ico` (9) | Windows icon |
| `idx` | Default | [Boundary](remain.md) | `idx` (1) | RT60 |
| `ifo` | Default | [Boundary](translated.md) | `ifo` (2) | DVD Video manager or title set |
| `imb` | Extended | [Estimate](../src/headers.rs) | `imb` (1) | Incredimail |
| `indd` | Default | [Boundary](remain.md) | `indd` (1) | InDesign File |
| `info` | Extended | [Estimate](../src/headers.rs) | `info` (1) | ZoomBrowser Thumbnail info |
| `iso` | Default | [Boundary](translated.md) | `iso` (1) | ISO |
| `it` | Extended | [Mixed](../src/boundaries.rs) | `it` (1) | Impulse Tracker |
| `itu` | Default | [Boundary](translated.md) | `itunes` (1) | iTunes |
| `jks` | Default | [Boundary](archive.md) | `jks` (1) | Java Keystore |
| `journal` | Default | [Boundary](translated.md) | `journal` (1) | Systemd journal |
| `jp2` | Default | [Boundary](media.md) | — | JPEG 2000 image |
| `jpg` | Default | [Boundary](../src/formats/mod.rs) | `jpg` (1) | JPEG image |
| `jsonlz4` | Default | [Boundary](archive.md) | `jsonlz4` (1) | Mozilla bookmarks |
| `kdb` | Extended | [Estimate](../src/headers.rs) | `kdb` (1) | KeePassX |
| `kdbx` | Extended | [Mixed](../src/boundaries.rs) | `kdbx` (1) | KeePassX |
| `key` | Default | [Boundary](translated.md) | `key` (1) | Synology AES key |
| `ldf` | Extended | [Mixed](../src/boundaries.rs) | `ldf` (1) | Microsoft SQL Server Log Data File |
| `lit` | Extended | [Estimate](../src/headers.rs) | `lit` (1) | Microsoft ITOL/ITLS |
| `lnk` | Default | [Boundary](translated.md) | `lnk` (1) | MS Windows Link |
| `logic` | Extended | [Estimate](../src/headers.rs) | `logic` (1) | Apple Logic Studio |
| `lso` | Default | [Boundary](translated.md) | `lso` (1) | Logic Platinum File |
| `luks` | Extended | [Estimate](technical.md) | `luks` (1) | LUKS encrypted file |
| `lxo` | Default | [Boundary](translated.md) | `lxo` (1) | lxo/lwo 3d model |
| `lz` | Extended | [Mixed](archive.md) | `lz` (1) | lzip compressed file |
| `lzh` | Default | [Boundary](archive.md) | `lzh` (11) | lzh/LArc archive |
| `lzo` | Default | [Boundary](archive.md) | `lzo` (1) | lzo archive |
| `m2ts` | Default | [Boundary](media.md) | `m2ts` (4) | Timestamped MPEG transport stream |
| `mat` | Extended | [Mixed](../src/boundaries.rs) | `mat` (1) | Matlab |
| `max` | Extended | [Estimate](../src/headers.rs) | `max` (1) | PaperPort |
| `maxis` | Extended | [Mixed](../src/boundaries.rs) | `maxis` (1) | Maxis games (ie. The Sims) |
| `mb` | Default | [Mixed](translated.md) | `mb` (3) | Maya and Maya Personal Learning Edition |
| `mcd` | Extended | [Estimate](technical.md) | `mcd` (1) | VectorWorks |
| `mdat` | Extended | [Boundary](remain.md) | `mov_mdat` (1) | Standalone QuickTime media data |
| `mdb` | Extended | [Estimate](../src/headers.rs) | `mdb` (1) | Microsoft Access database |
| `mdf` | Extended | [Mixed](../src/boundaries.rs) | `mdf` (1) | Microsoft SQL Server Master Database File |
| `mdp` | Default | [Boundary](translated.md) | `mdp` (1) | MediBang Paint Pro |
| `mfa` | Default | [Boundary](translated.md) | `mfa` (1) | The Games Factory Multimedia Fusion Files |
| `mfg` | Default | [Boundary](translated.md) | `mfg` (1) | Pro/ENGINEER Manufacturing |
| `mid` | Default | [Boundary](../src/extra.rs) | `mid` (1) | Standard MIDI sequence |
| `mig` | Default | [Boundary](remain.md) | `mig` (1) | Windows Migration Backup |
| `mk5` | Extended | [Estimate](technical.md) | `mk5` (1) | Custom CAD-CAM |
| `mkv` | Default | [Boundary](media.md) | `mkv` (1) | Matroska and WebM |
| `mlv` | Default | [Boundary](remain.md) | `mlv` (1) | Magic Lantern Video |
| `mobi` | Default | [Boundary](translated.md) | `mobi` (1) | Mobi e-book |
| `mp3` | Default | [Boundary](media.md) | `mp3` (7) | MPEG Layer III audio |
| `mp4` | Default | [Boundary](../src/formats/mod.rs) | `mov` (16) | ISO base media (MP4, MOV) |
| `mpg` | Default | [Boundary](media.md) | `mpg` (4) | MPEG program and video streams |
| `mpl` | Extended | [Mixed](../src/boundaries.rs) | `mpl` (1) | AVCHD playlist |
| `mrw` | Default | [Boundary](translated.md) | `mrw` (1) | Minolta Raw picture |
| `msa` | Extended | [Boundary](translated.md) | `msa` (2) | Mensura |
| `mus` | Default | [Boundary](translated.md) | `mus` (1) | Finale Music Score |
| `mxf` | Default | [Boundary](remain.md) | `mxf` (1) | Material Exchange Format |
| `myi` | Extended | [Mixed](../src/boundaries.rs) | `mysql` (2) | MySQL (myi/frm) |
| `myo` | Default | [Boundary](translated.md) | `myo` (1) | Mind Your Own Business |
| `nd2` | Extended | [Mixed](../src/boundaries.rs) | `nd2` (1) | NIS-Elements |
| `nds` | Extended | [Mixed](../src/boundaries.rs) | `nds` (1) | Nintendo DS Game ROM Image |
| `nes` | Extended | [Boundary](translated.md) | `nes` (1) | Nintendo Entertainment System ROM image |
| `njx` | Default | [Boundary](translated.md) | `njx` (1) | NJStar Document |
| `nk2` | Default | [Boundary](remain.md) | `nk2` (1) | Outlook Nickfile |
| `nsf` | Extended | [Estimate](technical.md) | `nsf` (1) | Lotus Notes |
| `oci` | Default | [Boundary](translated.md) | `oci` (1) | OpenCanvas Image |
| `ogg` | Default | [Boundary](../src/extra.rs) | `ogg` (1) | Ogg single-stream audio/video |
| `one` | Default | [Boundary](translated.md) | `one` (1) | Microsoft OneNote |
| `orf` | Extended | [Mixed](../src/boundaries.rs) | `orf` (2) | Olympus Raw Format picture |
| `pa` | Default | [Boundary](translated.md) | `pa` (1) | PowerArchiver |
| `paf` | Extended | [Estimate](../src/headers.rs) | `paf` (1) | Personal Ancestral File |
| `pap` | Extended | [Estimate](../src/headers.rs) | `pap` (1) | Papyrus word file |
| `par2` | Default | [Boundary](translated.md) | `par2` (1) | parchive |
| `pcap` | Default | [Boundary](translated.md) | `pcap` (2) | tcpdump capture file |
| `pcb` | Extended | [Estimate](../src/headers.rs) | `pcb` (1) | PCB Wizard |
| `pct` | Extended | [Mixed](../src/boundaries.rs) | `pct` (1) | Macintosh Picture |
| `pcx` | Default | [Boundary](media.md) | `pcx` (1) | PC Paintbrush image |
| `pdb` | Default | [Boundary](remain.md) | `pdb` (1) | Protein Data Bank data |
| `pdf` | Default | [Boundary](../src/formats/mod.rs) | `pdf` (1) | Portable Document Format |
| `pds` | Extended | [Estimate](../src/headers.rs) | `pds` (1) | Reson - Sonar Data |
| `pf` | Default | [Boundary](translated.md) | `pf` (1) | Windows prefetch file |
| `pfx` | Default | [Boundary](translated.md) | `pfx` (1) | PKCS#12 keys |
| `plist` | Extended | [Mixed](../src/boundaries.rs) | `plist` (1) | Apple binary property list |
| `plr` | Default | [Boundary](translated.md) | `plr` (1) | Terraria Player File |
| `plt` | Extended | [Estimate](../src/headers.rs) | `plt` (1) | Gerber Graphix Advantage |
| `png` | Default | [Boundary](../src/formats/mod.rs) | `png` (3) | PNG, JNG and MNG images |
| `pnm` | Default | [Boundary](media.md) | `pnm` (6) | Binary and ASCII Netpbm images |
| `prc` | Extended | [Mixed](../src/boundaries.rs) | `prc` (1) | PalmOS application |
| `prd` | Extended | [Estimate](technical.md) | `prd` (1) | Paessler PRTG |
| `prt` | Default | [Boundary](translated.md) | `prt` (1) | Pro/ENGINEER Model |
| `ps` | Default | [Boundary](translated.md) | `ps` (1) | PostScript or Encapsulated PostScript document |
| `psb` | Default | [Boundary](media.md) | `psb` (1) | Photoshop large document |
| `psd` | Default | [Boundary](../src/extra.rs) | `psd` (1) | Photoshop document |
| `psf` | Default | [Boundary](translated.md) | `psf` (1) | Print Shop |
| `psp` | Default | [Boundary](translated.md) | `psp` (1) | Paint Shop Pro Image File |
| `pst` | Default | [Mixed](translated.md) | `pst` (3) | Outlook PST, DBX and WAB |
| `ptb` | Extended | [Estimate](technical.md) | `ptb` (1) | PowerTab |
| `ptf` | Extended | [Estimate](../src/headers.rs) | `ptf` (1) | Pro Tools session File |
| `pyc` | Extended | [Mixed](../src/boundaries.rs) | `pyc` (14) | Python Compiled Script |
| `pzf` | Default | [Boundary](translated.md) | `pzf` (1) | GraphPrism 4 |
| `pzh` | Extended | [Estimate](technical.md) | `pzh` (1) | Presto |
| `qbb` | Default | [Mixed](translated.md) | `qbb` (4) | QuickBooks QBB, QBMB and QBW |
| `qdf` | Extended | [Estimate](technical.md) | `qdf` (1) | Quicken |
| `qkt` | Extended | [Mixed](../src/boundaries.rs) | `qkt` (1) | Apple QuickTake 100 |
| `qoi` | Default | [Boundary](../src/extra.rs) | — | Quite OK Image |
| `qxd` | Extended | [Estimate](../src/headers.rs) | `qxd` (3) | QuarkXpress Document |
| `r3d` | Extended | [Mixed](../src/boundaries.rs) | `r3d` (2) | RED r3d camera |
| `ra` | Default | [Boundary](translated.md) | `ra` (1) | Real Audio |
| `raf` | Default | [Boundary](media.md) | `raf` (1) | Fujifilm raw image |
| `rar` | Default | [Boundary](translated.md) | `rar` (2) | Rar archive |
| `raw` | Extended | [Estimate](../src/headers.rs) | `raw` (1) | Contax picture RAW |
| `rdc` | Extended | [Mixed](../src/boundaries.rs) | `rdc` (1) | Rollei picture |
| `reg` | Extended | [Mixed](../src/boundaries.rs) | `reg` (2) | Windows Registry |
| `res` | Extended | [Mixed](../src/boundaries.rs) | `res` (1) | Microsoft Visual Studio Resource file |
| `rfp` | Extended | [Estimate](../src/headers.rs) | `rfp` (1) | RoboForm |
| `riff` | Default | [Boundary](../src/formats/mod.rs) | `riff` (2) | RIFF media and RIFX After Effects projects |
| `rm` | Default | [Boundary](media.md) | `rm` (1) | RealMedia |
| `rns` | Extended | [Estimate](../src/headers.rs) | `rns` (1) | Reason Audio File |
| `rpm` | Extended | [Mixed](archive.md) | `rpm` (1) | RPM package |
| `rtf` | Default | [Boundary](media.md) | — | Rich Text Format |
| `rvl` | Extended | [Estimate](technical.md) | `rvl` (1) | Revelation password |
| `rw2` | Extended | [Mixed](../src/boundaries.rs) | `rw2` (1) | Panasonic/Leica RAW |
| `rx2` | Default | [Boundary](translated.md) | `rx2` (1) | Zotope RX 2, Audio Repair Software file |
| `sav` | Extended | [Mixed](../src/boundaries.rs) | `spss` (1) | SPSS (Statistical Package for the Social Sciences) saved data |
| `save` | Extended | [Estimate](../src/headers.rs) | `save` (1) | Assassin's Creed II |
| `sdsk` | Extended | [Estimate](../src/headers.rs) | `sdsk` (1) | SafeHouse virtual disk |
| `sdw` | Extended | [Estimate](../src/headers.rs) | `sdw` (1) | Microsoft Jet DB / Sage Simply Accounting database |
| `ses` | Extended | [Estimate](../src/headers.rs) | `ses` (1) | Cool Edit/Adobe Audition session |
| `sgcta` | Extended | [Estimate](../src/headers.rs) | `sgcta` (1) | Ciel |
| `shn` | Extended | [Estimate](../src/headers.rs) | `shn` (1) | Shorten audio file |
| `shp` | Default | [Boundary](translated.md) | `shp` (1) | ESRI Shapefile |
| `sib` | Extended | [Estimate](../src/headers.rs) | `sib` (1) | Sibelius |
| `sit` | Extended | [Estimate](../src/headers.rs) | `sit` (1), `stuffit` (1) | Mikron image and StuffIt archive |
| `skd` | Extended | [Estimate](../src/headers.rs) | `skd` (1) | AutoSketch drawing |
| `skp` | Extended | [Estimate](../src/headers.rs) | `skp` (1) | SketchUp |
| `snag` | Default | [Boundary](remain.md) | `snag` (1) | Snagit |
| `snz` | Extended | [Estimate](textvol.md) | `snz` (2) | Olfaction SeeNez odorama |
| `sp3` | Default | [Boundary](translated.md) | `sp3` (2) | Sisporto SP3/SPM |
| `sparseimage` | Extended | [Mixed](../src/boundaries.rs) | `filevault` (1) | Filevault |
| `spe` | Default | [Boundary](translated.md) | `spe` (1) | WinSpec bitmap image |
| `spf` | Default | [Boundary](remain.md) | `spf` (1) | ShadowProtect |
| `sqlite` | Default | [Boundary](../src/formats/mod.rs) | `sqlite` (1) | SQLite database |
| `sqm` | Extended | [Estimate](../src/headers.rs) | `sqm` (1) | Windows Live Messenger Log File |
| `steuer2014` | Extended | [Estimate](technical.md) | `steuer2014` (1) | Steuer 2014/... |
| `stl` | Default | [Boundary](translated.md) | `stl` (1) | Stereolithography CAD (Binary format) |
| `studio` | Default | [Boundary](translated.md) | `studio` (1) | Silhouette Cameo cutting machine |
| `swf` | Default | [Boundary](media.md) | `swf` (3) | Shockwave Flash |
| `tar` | Default | [Boundary](../src/formats/mod.rs) | `tar` (2) | Tape archive |
| `tax` | Extended | [Estimate](../src/headers.rs) | `tax` (1) | Turbo Tax |
| `tg` | Extended | [Estimate](../src/headers.rs) | `tg` (1) | Tux Guitar 1.2 |
| `tga` | Extended | [Boundary](identify.md#tga-images) | — | TGA 2.0 image with a validated footer |
| `tib` | Extended | [Mixed](remain.md) | `tib` (2) | Acronis True Image |
| `tif` | Default | [Boundary](../src/extra.rs) | `tiff` (2) | TIFF image |
| `tivo` | Default | [Boundary](translated.md) | `tivo` (1) | TiVo video record |
| `torrent` | Default | [Boundary](archive.md) | `torrent` (1) | Torrent |
| `tph` | Default | [Boundary](translated.md) | `tph` (1) | Pro/ENGINEER ToolPath |
| `tpl` | Extended | [Estimate](../src/headers.rs) | `tpl` (1) | Adobe Tool Preset |
| `ts` | Default | [Boundary](media.md) | `ts` (2) | MPEG transport stream |
| `ttf` | Default | [Boundary](translated.md) | `ttf` (1) | TrueType Font |
| `txt` | Extended | [Mixed](textvol.md) | `txt` (167) | Prose, source code, scripts and mail |
| `tz` | Extended | [Mixed](../src/boundaries.rs) | `tz` (2) | Timezone info |
| `v2i` | Extended | [Estimate](technical.md) | `v2i` (1) | v2i backup |
| `vault` | Default | [Boundary](remain.md) | `vault` (1) | McAfee Anti-Theft/FileVault |
| `vdi` | Default | [Boundary](translated.md) | `vdi` (1) | Virtual desktop infrastructure 1.1 |
| `vdj` | Extended | [Estimate](../src/headers.rs) | `vdj` (1) | VirtualDJ |
| `veg` | Default | [Boundary](translated.md) | `veg` (1) | Sony Vegas |
| `vfb` | Default | [Boundary](translated.md) | `vfb` (1) | FontLab |
| `vib` | Extended | [Estimate](../src/headers.rs) | `vib` (1) | Veeam Incremental Backup |
| `vmdk` | Extended | [Mixed](../src/boundaries.rs) | `vmdk` (4) | VMWare |
| `vmg` | Default | [Boundary](translated.md) | `vmg` (1) | Nokia Text Message |
| `wad` | Default | [Boundary](translated.md) | `wad` (2) | Doom |
| `wallet` | Extended | [Estimate](../src/headers.rs) | `wallet` (3) | Armory and multibit wallets |
| `wdp` | Default | [Boundary](technical.md) | `wdp` (1) | JPEG XR |
| `wee` | Default | [Boundary](translated.md) | `wee` (1) | weecast |
| `wim` | Default | [Boundary](translated.md) | `wim` (1) | Windows imaging (WIM) image |
| `win` | Extended | [Estimate](remain.md) | `win` (1) | Opera preferences |
| `wks` | Extended | [Mixed](../src/boundaries.rs) | `wks` (2) | Lotus 1-2-3 |
| `wld` | Extended | [Mixed](../src/boundaries.rs) | `wld` (1) | Terraria world |
| `wmf` | Default | [Boundary](translated.md) | `wmf` (2) | Microsoft Windows Metafile |
| `wnk` | Extended | [Estimate](../src/headers.rs) | `wnk` (1) | Wink |
| `woff` | Default | [Boundary](translated.md) | `woff` (1) | Web Open Font Format |
| `wpb` | Extended | [Estimate](../src/headers.rs) | `wpb` (1) | OpenCanvas |
| `wpd` | Default | [Boundary](translated.md) | `wpd` (1) | Corel Documents |
| `wtv` | Default | [Boundary](translated.md) | `wtv` (1) | Windows Media Center TV |
| `wv` | Default | [Boundary](media.md) | `wv` (1) | WavPack audio |
| `x3f` | Extended | [Mixed](../src/boundaries.rs) | `x3f` (1) | Sigma/Foveon X3 raw picture |
| `x3i` | Extended | [Estimate](../src/headers.rs) | `x3i` (1) | Sigma/Foveon X3 raw picture |
| `x4a` | Default | [Boundary](technical.md) | `x4a` (1) | Yamaha-YSFC |
| `xar` | Extended | [Mixed](../src/boundaries.rs) | `xar` (1) | xar archive |
| `xcf` | Extended | [Mixed](../src/boundaries.rs) | `xcf` (3) | Gimp XCF File |
| `xfi` | Extended | [Estimate](../src/headers.rs) | `xfi` (1) | XFI Electronic Fuel Injection Systems |
| `xfs` | Extended | [Mixed](../src/boundaries.rs) | `xfs` (7) | XFS metadata |
| `xm` | Default | [Boundary](technical.md) | `xm` (1) | FastTrackerII Extended Module |
| `xml` | Extended | [Estimate](textvol.md) | `xml` (1) | Symantec GETRS encrypted container |
| `xpt` | Default | [Boundary](translated.md) | `xpt` (1) | Mozilla XPCOM Type Library |
| `xsv` | Default | [Boundary](translated.md) | `xsv` (1) | XBOX GTA San Andreas Save File |
| `xv` | Extended | [Mixed](../src/boundaries.rs) | `xv` (1) | XV thumbnail image |
| `xz` | Default | [Boundary](translated.md) | `xz` (1) | xz Archive |
| `z2d` | Extended | [Estimate](technical.md) | `z2d` (1) | ZeroCad |
| `zcode` | Extended | [Estimate](../src/headers.rs) | `zcode` (1) | Zortrax 3D printing |
| `zip` | Default | [Boundary](../src/formats/mod.rs) | `zip` (2) | ZIP archive and ZIP-based documents |
| `zpr` | Extended | [Estimate](technical.md) | `zpr` (1) | ZBrush |
