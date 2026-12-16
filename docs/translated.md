# PhotoRec boundary rules

The translated module covers **104 upstream format families** with 122 registered patterns before expansion of TrueType search tuples. Each entry in `src/translated/rules.rs` identifies the upstream source and callback. These counts describe this module alone. The scanner can select a different parser for a family and can restrict noisy patterns.

| Boundary method | Families | Keys |
| --- | ---: | --- |
| Fixed size | 4 | gct key plr xsv |
| Header length, sometimes scaled or adjusted | 36 | 1cd 3ds aseprite bin chm d2s dat dex evtx fds flp fm fxp gi hdr icc ifo itu lxo mb msa myo one pa pf pfx psf rx2 shp stl studio veg woff wpd wtv xpt |
| Footer with optional trailing data | 29 | als arj asm axp bkf cwk drw dxf e01 frm gp2 gp5 hr9 lso mfa mfg mobi mus njx prt ps pzf rar tivo tph vfb vmg wee xz |
| Record walks, tables and other multi-field layouts | 35 | a ab abr blend bpg clip dst elf emf evt fbx fcs fit fs h5 iso journal lnk mdp mrw nes oci par2 pcap psp pst qbb ra sp3 spe ttf vdi wad wim wmf |

## Interpretation

A structural finding has a format-derived boundary. Fixed sizes, declared sizes and matching end markers provide different levels of evidence. A file may still contain damaged data, inconsistent internal structures or embedded markers. None of these rules reports whole-file checksum verification. If a declared size runs past the bounded source view, recovery can report a partial result when requested. Invalid fields and arithmetic overflow reject the candidate.

The carvers operate on contiguous bytes. Record streams without a global length stop at the first unrecognized record. This can yield a valid prefix or join adjacent streams. A footer search uses overlapping 64 KiB windows and selects the earliest qualifying marker. The search stops at a repeated long header in formats with distinct long anchors. It cannot reliably distinguish a marker within the payload from a real terminator. XZ also checks the header, footer and index CRCs. RAR requires an unencrypted main header with a correct CRC and one of the mapped end records.

The mapping covers specific variants. Examples include Internet Explorer cache DAT, size-bearing WordPerfect documents, Aseprite with valid frame lengths, uncompressed Blender files with conventional 32-bit or 64-bit block headers, and BPG with an explicit payload length. Unsupported variants include headers without usable lengths in DAT, MB, PST and QBB, encrypted RAR headers and zero-length BPG payloads. [NES 2.0](codecs.md) supports explicit PRG and CHR lengths. The upstream default enable flags are separate from boundary methods. FDS, MSA and NES are upstream opt-in families.

The Rust parsers include changes for bounded image scans. For example, the CHM length uses the full 64-bit field, VST FPCh counts bytes after the first eight, XZ requires more evidence than the two-byte marker, and ELF uses file-backed section and segment ranges. The ELF size ceiling here follows the upstream 10 MiB hint. Record walkers cap work at one million records or a smaller format-specific limit. The caller's view, cancellation token and cumulative probe budget also apply.

## Regeneration

Use Python 3.9 or newer and GCC on Linux with the trusted upstream checkout at the revision in `NOTICE`. Run these commands at the Rust repository root.

```sh
python3 tools/translate.py /path/to/testdisk --check
python3 tools/translate.py /path/to/testdisk
cargo test --lib translated
cargo test --test translated
```

The first command checks the generated table without writing it. The second regenerates it. The tool compiles and runs registration code from the checkout, so only use trusted source. It collects callback identities, signatures, offsets, descriptions, size ceilings, packed field positions, literal fixed sizes, footer arrays and trailing lengths. The selected handlers, arithmetic, lower bounds and variant filters are reviewed mappings in the Python tool. The additional validators and variable-layout parsers are hand-written Rust. New upstream handlers need review. Neither the Rust build nor runtime requires Python, upstream sources or a C parser.
