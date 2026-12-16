# PhotoRec end checks by format

Of 98 [estimate-only keys](formats.md#how-rescue-finds-the-end), 93 have no
registered PhotoRec header that assigns a data or final file check. The other
5 have checks that still leave the original length uncertain. A **Mixed**
key can yield a boundary for one variant and an estimate for another.

| PhotoRec header functions for a key | Rust Boundary | Rust Mixed | Rust Estimate | Keys |
| --- | ---: | ---: | ---: | ---: |
| No header assigns a check | 17 | 50 | 93 | 160 |
| Some headers assign a check | 0 | 9 | 0 | 9 |
| Every header assigns a check | 160 | 8 | 5 | 173 |
| Separate Rust selector | 5 | 0 | 0 | 5 |

Counts use the extended catalog. A C header can assign checks conditionally.
The table counts a function once if **any** branch assigns a check. It does
not imply that the check runs for every file, determines an exact length or
has identical Rust behavior.

## Why estimates remain when C assigns a check

| Key | Rust end | Evidence and limits |
| --- | --- | --- |
| `bfa` | Estimate | C checks a minimum. Rust adds the header to the declared payload as a lower bound. Padding can follow. |
| `dat` | Mixed | The IE callback sets a size. Account and history headers supply only minimums. |
| `dovecot` | Estimate | C checks the beginning of the data stream. Rust tests the 80 KiB zero run and following bytes. Neither test locates the end. |
| `drw` | Mixed | The Pro/ENGINEER reader checks a footer. The Designer reader has no C end check. |
| `ecryptfs` | Mixed | C allows up to 1 MiB beyond the plaintext length. Rust also measures encrypted extents when geometry is available. |
| `exe` | Mixed | PE sections supply a size. The NE and DOS with i386 COFF branches have no C end check. Rust also measures conventional NE layouts. |
| `fasttxt` | Mixed | C mixes text runs, specialized footers and header-only UTF-16 XML. Rust checks selected terminated formats including ASCII STL and estimates plain runs. |
| `fh5` | Mixed | C allows up to 4 KiB beyond the declared data. Rust checks an AGD1 dictionary and record references, retaining the capped estimate for unsupported layouts. |
| `fp7` | Estimate | Both round the available length down to a 4 KiB page boundary. |
| `gpg` | Mixed | Both walk packet lengths. Old indeterminate encrypted packets can leave the end unknown. |
| `mb` | Mixed | Maya has a declared length. The MPLE registration has no C end check. |
| `orf` | Mixed | IIRO uses TIFF directories. The IIRS registration has no C end check. Rust measures simple uncompressed IIRS strips. |
| `pct` | Mixed | C rounds down using the wrapped length. Rust prefers a matching EndPic opcode and uses a rounded estimate otherwise. |
| `pst` | Mixed | PST and DBX have length checks. The Windows Address Book registration has no C end check. |
| `qbb` | Mixed | QBB and the MAUI variant of QBW have length checks. The Sybase QBW registration has no C end check. |
| `r3d` | Mixed | RED1 has an atom walk. The RED2 registration has no C end check. Rust checks for a conventional atom index and trailer. |
| `rw2` | Mixed | C checks TIFF references but deliberately avoids truncating RW2. Rust measures selected simple Panasonic RAW 1 layouts. Private data can follow other layouts. |
| `snz` | Estimate | Both scan a text run. A non-text byte is a heuristic stopping point. |
| `tib` | Mixed | C checks v2 sectors only. Rust estimates v1 and v2 without the trailer, trimming trailing zero sectors for v2. |
| `txt` | Mixed | Both use text runs and selected format cues. Rust measures terminated HTML, vCard and EMLX where recognized. |
| `win` | Estimate | Both scan Opera preferences as text. Rust stops at invalid UTF-8 or a disallowed control byte. |
| `xfs` | Mixed | The superblock supplies a block size. C stops immediately for other metadata. Rust measures corroborated AGF sectors and otherwise estimates 512 bytes. |

## Header functions

Each row links to the function definition in [TestDisk at the reference revision](https://github.com/cgsecurity/testdisk/tree/1656893508ab347212b9694e3fef40e6c26c3be4/src).
The 410 key and function pairs below cover 782
recovery registrations. Repeated signatures for the same pair share a row.
Some functions serve more than one key, including `mp4` and `mdat`.
Rust end describes the entire key in extended mode. For the Rust code or format
notes, follow the End links in the [key index](formats.md#key-index).

* **Header** means no explicit minimum or subsequent check. A header can perform further validation before accepting a candidate.
* **Minimum** means a `min_filesize` assignment without a subsequent check.
* **Callback** means a non-null `data_check` or `file_check` assignment. Data checks inspect the growing recovery. File checks can reject or trim the result.
* **Fields** lists explicit writes to `min_filesize` (min) and `calculated_file_size` (size). A size can be a lower bound or an initial value for a record walk.

The header column omits `header_check_`. Data and File omit `data_check_`
and `file_check_`. A dash means no assignment of that kind was found.
The extractor reads the pinned C source, including branches controlled by build
options, and follows local header helpers. It records assignments made when setting
up a recovery, excluding later callback changes, scanner limits, rename functions
and non-recovery hints. It does not run the C code. See [reproduction steps](formats.md#reproduce-the-inventory)
for the full JSON including helper names and the non-recovery rows.

| Key | Rust end | C header | Evidence | Fields | Data | File |
| --- | --- | --- | --- | --- | --- | --- |
| `1cd` | Boundary | [`1cd`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_1cd.c#L61) | Callback | size | `size` | `size` |
| `3dm` | Mixed | [`3dm`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_3dm.c#L53) | Header | — | — | — |
| `3ds` | Boundary | [`3ds`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_3ds.c#L60) | Callback | size | `size` | `size` |
| `7z` | Boundary | [`7z`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_7z.c#L64) | Callback | min, size | `size` | `size` |
| `a` | Boundary | [`a`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_a.c#L64) | Header | — | — | — |
| `ab` | Boundary | [`addressbook`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ab.c#L95) | Callback | size | `addressbook` | `size` |
| `abr` | Boundary | [`abr`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_abr.c#L91) | Callback | min, size | `abr` | `size` |
| `acb` | Mixed | [`acb`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_acb.c#L52) | Header | — | — | — |
| `accdb` | Estimate | [`accdb`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mdb.c#L63) | Header | — | — | — |
| `ace` | Boundary | [`ace`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ace.c#L214) | Callback | min | — | `ace` |
| `ado` | Estimate | [`ado`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ado.c#L53) | Header | — | — | — |
| `afdesign` | Estimate | [`afdesign`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_afdesign.c#L72) | Minimum | min | — | — |
| `ahn` | Estimate | [`ahn`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ahn.c#L53) | Header | — | — | — |
| `aif` | Boundary | [`aif`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_aif.c#L61) | Callback | size | `size` | `size` |
| `all` | Estimate | [`all`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_all.c#L53) | Minimum | min | — | — |
| `als` | Boundary | [`als`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_als.c#L71) | Callback | — | — | `als` |
| `amd` | Estimate | [`amd`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_amd.c#L54) | Header | — | — | — |
| `amd` | Estimate | [`amt`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_amd.c#L73) | Header | — | — | — |
| `amr` | Boundary | [`amr`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_amr.c#L97) | Callback | size | `amr` | `size` |
| `apa` | Estimate | [`apa`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_apa.c#L54) | Header | — | — | — |
| `ape` | Boundary | [`ape`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ape.c#L110) | Header | — | — | — |
| `apple` | Mixed | [`apple`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_apple.c#L51) | Header | — | — | — |
| `ari` | Estimate | [`ari`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ari.c#L66) | Minimum | min | — | — |
| `arj` | Boundary | [`arj`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_arj.c#L141) | Callback | size | `size` | `arj`, `size` |
| `aseprite` | Boundary | [`aseprite`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_aseprite.c#L86) | Callback | size | `size` | `size` |
| `asf` | Boundary | [`asf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_asf.c#L80) | Callback | min, size | `size` | `size` |
| `asl` | Mixed | [`asl`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_asl.c#L52) | Header | — | — | — |
| `asm` | Boundary | [`asm`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_asm.c#L69) | Callback | — | — | `asm` |
| `atd` | Estimate | [`atd`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_atd.c#L52) | Header | — | — | — |
| `au` | Boundary | [`au`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_au.c#L65) | Callback | min, size | `size` | `size` |
| `axp` | Boundary | [`axp`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_axp.c#L102) | Callback | min | `axp` | `axp` |
| `axx` | Boundary | [`axx`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_axx.c#L121) | Callback | min | — | `axx` |
| `bac` | Boundary | [`bac`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_bac.c#L120) | Callback | min, size | `bac` | `size` |
| `bdm` | Mixed | [`bdm`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_bdm.c#L52) | Header | — | — | — |
| `bfa` | Estimate | [`bfa`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_bfa.c#L66) | Callback | size | — | `size_min` |
| `bim` | Estimate | [`bim`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_bim.c#L52) | Header | — | — | — |
| `bin` | Boundary | [`bin`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_bin.c#L63) | Callback | min, size | `size` | `size` |
| `binvox` | Mixed | [`binvox`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_binvox.c#L52) | Header | — | — | — |
| `bkf` | Boundary | [`bkf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_bkf.c#L95) | Callback | min | — | `bkf` |
| `blend` | Boundary | [`blend`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_bld.c#L244) | Callback | size | `blend4be`, `blend4le`, `blend8be`, `blend8le` | `size` |
| `bmp` | Boundary | [`bmp`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_bmp.c#L102) | Callback | min, size | `size` | `size` |
| `bpg` | Boundary | [`bpg`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_bpg.c#L96) | Callback | size | `size` | `size` |
| `bvr` | Boundary | [`bvr`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_bvr.c#L82) | Callback | — | `bvr` | `size` |
| `bz2` | Boundary | [`bz2`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_bz2.c#L53) | Header | — | — | — |
| `c4d` | Estimate | [`c4d`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_c4d.c#L52) | Header | — | — | — |
| `cab` | Boundary | [`cab`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_cab.c#L69) | Callback | size | `size` | `size` |
| `caf` | Boundary | [`caf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_caf.c#L121) | Callback | min, size | `caf` | `size` |
| `cam` | Estimate | [`cam`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_cam.c#L52) | Header | — | — | — |
| `catdrawing` | Estimate | [`catdrawing`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_catdrawing.c#L52) | Header | — | — | — |
| `cdt` | Estimate | [`cdt`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_cdt.c#L52) | Header | — | — | — |
| `che` | Boundary | [`che`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_che.c#L110) | Callback | min | — | `che` |
| `chm` | Boundary | [`chm`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_chm.c#L53) | Callback | size | `size` | `size` |
| `class` | Boundary | [`class`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_class.c#L61) | Header | — | — | — |
| `clip` | Boundary | [`clip`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_clip.c#L98) | Callback | min, size | `clip` | `size` |
| `comicdoc` | Estimate | [`cm`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_cm.c#L52) | Header | — | — | — |
| `cow` | Mixed | [`qcow1`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_cow.c#L98) | Minimum | min | — | — |
| `cow` | Mixed | [`qcow2`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_cow.c#L133) | Minimum | min | — | — |
| `cp` | Mixed | [`compress`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_compress.c#L52) | Header | — | — | — |
| `cpi` | Mixed | [`cpi`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_cpi.c#L52) | Header | — | — | — |
| `crw` | Boundary | [`crw`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_crw.c#L66) | Callback | — | — | `crw` |
| `csh` | Mixed | [`csh`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_csh.c#L52) | Header | — | — | — |
| `cwk` | Boundary | [`cwk`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_cwk.c#L88) | Callback | — | — | `cwk` |
| `d2s` | Boundary | [`d2s`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_d2s.c#L78) | Callback | size | `size` | `size` |
| `dad` | Boundary | [`dad`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dad.c#L98) | Callback | min | `dad` | `size_max` |
| `dar` | Estimate | [`dar`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dar.c#L53) | Header | — | — | — |
| `dat` | Mixed | [`dat`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dat.c#L52) | Minimum | min | — | — |
| `dat` | Mixed | [`datIE`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dat.c#L68) | Callback | min, size | `size` | `size` |
| `dat` | Mixed | [`dat_history10`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dat.c#L108) | Minimum | min | — | — |
| `dat` | Mixed | [`dat_history4`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dat.c#L90) | Minimum | min | — | — |
| `db` | Mixed | [`DB`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_DB.c#L51) | Header | — | — | — |
| `db` | Mixed | [`berkeley_le`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_berkeley.c#L52) | Minimum | min | — | — |
| `dbf` | Boundary | [`dbf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dbf.c#L53) | Header | — | — | — |
| `dbn` | Estimate | [`dbn`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dbn.c#L54) | Header | — | — | — |
| `dcm` | Mixed | [`dcm`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dcm.c#L52) | Header | — | — | — |
| `ddf` | Estimate | [`ddf3`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ddf.c#L112) | Header | — | — | — |
| `ddf` | Estimate | [`ddf4`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ddf.c#L129) | Header | — | — | — |
| `ddf` | Estimate | [`ddf5`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ddf.c#L146) | Header | — | — | — |
| `dex` | Boundary | [`dex`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dex.c#L83) | Callback | size | `size` | `size` |
| `diskimage` | Estimate | [`dim`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dim.c#L51) | Header | — | — | — |
| `djv` | Boundary | [`djv`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_djv.c#L61) | Callback | size | `size` | `size` |
| `dmp` | Estimate | [`dmp`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dmp.c#L53) | Header | — | — | — |
| `doc` | Boundary | [`doc`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_doc.c#L2008) | Callback | — | — | `doc` |
| `dovecot` | Estimate | [`dovecot`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dovecot.c#L108) | Callback | min | `dovecot` | — |
| `dpx` | Boundary | [`dpx`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dpx.c#L77) | Callback | size | `size` | `size` |
| `drw` | Mixed | [`drw`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_drw.c#L69) | Callback | — | — | `drw` |
| `drw` | Mixed | [`drw2`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_drw2.c#L53) | Header | — | — | — |
| `ds2` | Estimate | [`ds2`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ds2.c#L67) | Minimum | min | — | — |
| `dss` | Estimate | [`dss`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dss.c#L69) | Minimum | min | — | — |
| `dsstore` | Mixed | [`ds_store`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ds_store.c#L64) | Minimum | min | — | — |
| `dst` | Boundary | [`dst`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dst.c#L53) | Callback | size | `size` | `size` |
| `dta` | Mixed | [`dta`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dta.c#L52) | Header | — | — | — |
| `dump` | Mixed | [`dump`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dump.c#L135) | Header | — | — | — |
| `dump` | Mixed | [`pgdump`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_pgdump.c#L105) | Header | — | — | — |
| `dv` | Boundary | [`dv`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dv.c#L219) | Callback | — | `NTSC`, `PAL` | `dv_NTSC`, `dv_PAL` |
| `dvi` | Mixed | [`dvi`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dvi.c#L53) | Minimum | min | — | — |
| `dvr` | Estimate | [`dvr`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dvr.c#L53) | Minimum | min | — | — |
| `dwg` | Estimate | [`dwg`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dwg.c#L52) | Header | — | — | — |
| `dxf` | Boundary | [`dxf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_dxf.c#L96) | Callback | — | `dxf` | `dxf` |
| `e01` | Boundary | [`e01`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_e01.c#L104) | Callback | — | — | `e01` |
| `ecryptfs` | Mixed | [`ecryptfs`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ecryptfs.c#L80) | Callback | min, size | — | `ecryptfs` |
| `edb` | Estimate | [`edb`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_edb.c#L53) | Header | — | — | — |
| `elf` | Boundary | [`elf32_lsb`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_elf.c#L129) | Minimum | min | — | — |
| `elf` | Boundary | [`elf32_msb`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_elf.c#L155) | Minimum | min | — | — |
| `elf` | Boundary | [`elf64_lsb`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_elf.c#L181) | Minimum | min | — | — |
| `elf` | Boundary | [`elf64_msb`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_elf.c#L207) | Minimum | min | — | — |
| `emf` | Boundary | [`emf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_emf.c#L380) | Callback | size | `emf` | `size` |
| `ess` | Mixed | [`ess`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ess.c#L52) | Header | — | — | — |
| `evt` | Boundary | [`evt`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_evt.c#L106) | Callback | size | `evt` | `size` |
| `evtx` | Boundary | [`evtx`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_evtx.c#L70) | Callback | size | `size` | `size` |
| `exe` | Mixed | [`exe`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_exe.c#L826) | Callback | min, size | `size` | `size` |
| `exr` | Boundary | [`exr`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_exr.c#L53) | Minimum | min | — | — |
| `exs` | Estimate | [`exs`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_exs.c#L72) | Header | — | — | — |
| `ext2` | Boundary | [`ext2_fs`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ext2.c#L54) | Callback | size | `size` | `size` |
| `fasttxt` | Mixed | [`dc`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_txt.c#L1053) | Callback | — | `txt` | `size` |
| `fasttxt` | Mixed | [`ers`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_txt.c#L1086) | Callback | — | `txt` | `ers` |
| `fasttxt` | Mixed | [`fasttxt`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_txt.c#L1111) | Callback | min | `txt` | `size` |
| `fasttxt` | Mixed | [`html`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_txt.c#L1167) | Callback | — | `html` | `size` |
| `fasttxt` | Mixed | [`ics`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_txt.c#L1200) | Callback | — | `txt` | `size` |
| `fasttxt` | Mixed | [`mbox`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_txt.c#L1281) | Callback | — | `txt` | `size` |
| `fasttxt` | Mixed | [`mol2`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_txt.c#L1332) | Callback | — | `txt` | `size` |
| `fasttxt` | Mixed | [`perlm`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_txt.c#L1354) | Callback | — | `txt` | `size` |
| `fasttxt` | Mixed | [`rtf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_txt.c#L1400) | Callback | — | `txt` | `size` |
| `fasttxt` | Mixed | [`smil`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_txt.c#L1442) | Callback | — | `txt` | `smil` |
| `fasttxt` | Mixed | [`stl`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_txt.c#L1497) | Callback | — | `txt` | `size` |
| `fasttxt` | Mixed | [`svg`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_txt.c#L1527) | Callback | — | — | `svg` |
| `fasttxt` | Mixed | [`thunderbird`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_txt.c#L1551) | Callback | — | `txt` | `size` |
| `fasttxt` | Mixed | [`ttd`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_txt.c#L1589) | Callback | — | `ttd` | `size_max` |
| `fasttxt` | Mixed | [`vbm`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_txt.c#L1987) | Callback | — | `txt` | `vbm` |
| `fasttxt` | Mixed | [`xml`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_txt.c#L2143) | Callback | — | `html`, `txt` | `gpx`, `svg`, `xml` |
| `fasttxt` | Mixed | [`xml_utf16`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_txt.c#L2232) | Header | — | — | — |
| `fasttxt` | Mixed | [`xml_utf8`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_txt.c#L2202) | Callback | — | `xml_utf8` | `xml` |
| `fasttxt` | Mixed | [`xmp`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_txt.c#L2261) | Callback | — | `txt` | `size` |
| `fat` | Boundary | [`fat`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_fat.c#L79) | Callback | size | `size` | `size` |
| `fbf` | Estimate | [`fbf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_fbf.c#L52) | Header | — | — | — |
| `fbk` | Estimate | [`fbk`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_fbk.c#L52) | Header | — | — | — |
| `fbx` | Boundary | [`fbx`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_fbx.c#L65) | Callback | — | — | `fbx` |
| `fcp` | Estimate | [`fcp`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_fcp.c#L57) | Header | — | — | — |
| `fcs` | Boundary | [`fcs`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_fcs.c#L137) | Callback | min, size | `size` | `size` |
| `fdb` | Estimate | [`fdb`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_fdb.c#L52) | Header | — | — | — |
| `fds` | Boundary | [`fds`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_fds.c#L59) | Callback | min, size | `size` | `size` |
| `fh10` | Estimate | [`fh10`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_fh10.c#L54) | Minimum | min | — | — |
| `fh5` | Mixed | [`fh5`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_fh5.c#L76) | Callback | min, size | — | `fh5` |
| `fit` | Boundary | [`fit`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_fit.c#L64) | Callback | min, size | `size` | `size` |
| `fits` | Boundary | [`fits`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_fits.c#L228) | Callback | min, size | `fits` | `size` |
| `flac` | Boundary | [`flac`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_flac.c#L96) | Callback | min, size | `flac_metadata` | — |
| `flp` | Boundary | [`flp`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_flp.c#L65) | Callback | size | `size` | `size` |
| `flv` | Boundary | [`flv`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_flv.c#L121) | Callback | size | `flv` | `size` |
| `fm` | Boundary | [`fm`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_fm.c#L60) | Callback | size | `size` | `size` |
| `fob` | Estimate | [`fob`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_fob.c#L53) | Minimum | min | — | — |
| `fos` | Estimate | [`fos`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_fos.c#L52) | Minimum | min | — | — |
| `fp5` | Estimate | [`fp5`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_fp5.c#L51) | Header | — | — | — |
| `fp7` | Estimate | [`fp7`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_fp7.c#L61) | Callback | min | — | `fp7` |
| `freeway` | Estimate | [`freeway`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_freeway.c#L52) | Header | — | — | — |
| `frm` | Boundary | [`frm`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_frm.c#L69) | Callback | — | — | `frm` |
| `fs` | Boundary | [`fs`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_fs.c#L107) | Callback | size | `fs` | `size` |
| `fwd` | Estimate | [`fwd`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_fwd.c#L52) | Header | — | — | — |
| `fxp` | Boundary | [`fxp`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_fxp.c#L64) | Callback | size | `size` | `size` |
| `gam` | Estimate | [`gam`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_gam.c#L52) | Header | — | — | — |
| `gct` | Boundary | [`gct`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_gct.c#L52) | Callback | size | `size` | `size` |
| `gho` | Estimate | [`ghost`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_gho.c#L53) | Header | — | — | — |
| `gi` | Boundary | [`gi`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_gi.c#L60) | Callback | size | `size` | `size` |
| `gif` | Boundary | [`gif`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_gif.c#L265) | Callback | min, size | `gif` | `gif` |
| `gm` | Estimate | [`gm6`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_gm6.c#L85) | Header | — | — | — |
| `gm` | Estimate | [`gm81`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_gm6.c#L53) | Header | — | — | — |
| `gm` | Estimate | [`gmd`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_gm6.c#L101) | Header | — | — | — |
| `gm` | Estimate | [`gmk`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_gm6.c#L69) | Header | — | — | — |
| `gp2` | Boundary | [`gp2`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_gp2.c#L67) | Callback | — | — | `gp2` |
| `gp5` | Boundary | [`gp5`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_gp5.c#L69) | Callback | — | — | `gp5` |
| `gpg` | Mixed | [`gpg`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_gpg.c#L773) | Callback | — | — | `gpg` |
| `gpx` | Mixed | [`gpx`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_gpx.c#L53) | Header | — | — | — |
| `gsm` | Boundary | [`gsm`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_gsm.c#L88) | Callback | min, size | `gsm` | `size` |
| `gz` | Boundary | [`gz`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_gz.c#L186) | Callback | min, size | `size` | `bgzf`, `size` |
| `h5` | Boundary | [`hdf5`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_hdf5.c#L71) | Callback | size | `size` | `size` |
| `hdf` | Boundary | [`hdf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_hdf.c#L176) | Callback | — | — | `hdf` |
| `hdr` | Boundary | [`hdr`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_hdr.c#L67) | Callback | min, size | `size` | `size` |
| `hds` | Mixed | [`hds`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_hds.c#L65) | Header | — | — | — |
| `hm` | Estimate | [`hm`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_hm.c#L52) | Header | — | — | — |
| `hr9` | Boundary | [`hr9`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_hr9.c#L63) | Callback | — | — | `hr9` |
| `http` | Mixed | [`http`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_http.c#L52) | Header | — | — | — |
| `ibd` | Mixed | [`ibd`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ibd.c#L81) | Minimum | min | — | — |
| `icc` | Boundary | [`icc`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_icc.c#L53) | Callback | size | `size` | `size` |
| `icns` | Boundary | [`icns`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_icns.c#L112) | Callback | size | `size` | `size` |
| `ico` | Boundary | [`ico`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ico.c#L89) | Callback | size | `size` | `size` |
| `idx` | Boundary | [`idx`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_idx.c#L79) | Callback | min | `idx` | — |
| `ifo` | Boundary | [`ifo`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ifo.c#L61) | Callback | size | `size` | `size` |
| `imb` | Estimate | [`imb`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_imb.c#L52) | Minimum | min | — | — |
| `indd` | Boundary | [`indd`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_indd.c#L144) | Callback | size | — | `indd` |
| `info` | Estimate | [`info`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_info.c#L52) | Header | — | — | — |
| `iso` | Boundary | [`iso`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_iso.c#L54) | Callback | min, size | `size` | `size` |
| `it` | Mixed | [`it`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_it.c#L80) | Header | — | — | — |
| `itu` | Boundary | [`itunes`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_itu.c#L53) | Callback | min, size | `size` | `size` |
| `jks` | Boundary | [`jks`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_jks.c#L62) | Minimum | min | — | — |
| `journal` | Boundary | [`journal`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_journal.c#L98) | Callback | min, size | `size` | `size` |
| `jpg` | Boundary | [`jpg`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_jpg.c#L882) | Callback | min, size | `jpg` | `jpg` |
| `jsonlz4` | Boundary | [`jsonlz4`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_jsonlz4.c#L54) | Callback | size | `size` | `size_max` |
| `kdb` | Estimate | [`kdb`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_kdb.c#L52) | Minimum | min | — | — |
| `kdbx` | Mixed | [`kdbx`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_kdbx.c#L52) | Minimum | min | — | — |
| `key` | Boundary | [`key`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_key.c#L52) | Callback | size | `size` | `size` |
| `ldf` | Mixed | [`ldf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ldf.c#L53) | Header | — | — | — |
| `lit` | Estimate | [`lit`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_lit.c#L52) | Header | — | — | — |
| `lnk` | Boundary | [`lnk`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_lnk.c#L236) | Callback | size | `size` | `size` |
| `logic` | Estimate | [`logic`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_logic.c#L52) | Header | — | — | — |
| `lso` | Boundary | [`lso`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_lso.c#L65) | Callback | — | — | `lso` |
| `luks` | Estimate | [`luks`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_luks.c#L56) | Minimum | min | — | — |
| `lxo` | Boundary | [`lxo`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_lxo.c#L61) | Callback | size | `size` | `size` |
| `lz` | Mixed | [`lz`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_lz.c#L52) | Header | — | — | — |
| `lzh` | Boundary | [`lzh`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_lzh.c#L136) | Header | — | — | — |
| `lzo` | Boundary | [`lzo`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_lzo.c#L52) | Header | — | — | — |
| `m2ts` | Boundary | [`m2t`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_m2ts.c#L260) | Callback | min, size | `ts_188` | `size_max` |
| `m2ts` | Boundary | [`m2ts`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_m2ts.c#L203) | Callback | min, size | `ts_192` | `size_max` |
| `mat` | Mixed | [`mat`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mat.c#L66) | Header | — | — | — |
| `max` | Estimate | [`max`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_max.c#L54) | Header | — | — | — |
| `maxis` | Mixed | [`maxis`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_maxis.c#L52) | Minimum | min | — | — |
| `mb` | Mixed | [`mb`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mb.c#L61) | Callback | min, size | `size` | `size` |
| `mb` | Mixed | [`mp`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mb.c#L85) | Minimum | min | — | — |
| `mcd` | Estimate | [`mcd`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mcd.c#L52) | Header | — | — | — |
| `mdat` | Boundary | [`mov_aux`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mov.c#L246) | Callback | min, size | `mov` | `size` |
| `mdb` | Estimate | [`mdb`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mdb.c#L78) | Header | — | — | — |
| `mdf` | Mixed | [`mdf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mdf.c#L54) | Header | — | — | — |
| `mdp` | Boundary | [`mdp`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mdp.c#L62) | Callback | size | `size` | `size` |
| `mfa` | Boundary | [`mfa`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mfa.c#L64) | Callback | — | — | `mfa` |
| `mfg` | Boundary | [`mfg`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mfg.c#L68) | Callback | — | — | `mfg` |
| `mid` | Boundary | [`mid`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mid.c#L147) | Callback | size | `midi` | `midi` |
| `mig` | Boundary | [`mig`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mig.c#L124) | Callback | — | — | `mig` |
| `mk5` | Estimate | [`mk5`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mk5.c#L52) | Header | — | — | — |
| `mkv` | Boundary | [`mkv`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mkv.c#L209) | Callback | size | `size` | `size` |
| `mlv` | Boundary | [`mlv`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mlv.c#L203) | Callback | size | `mlv`, `size` | `mlv`, `size` |
| `mobi` | Boundary | [`mobi`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mobi.c#L74) | Callback | — | — | `mobi` |
| `mp3` | Boundary | [`id3`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mp3.c#L462) | Callback | min, size | `id3` | `size` |
| `mp3` | Boundary | [`mp3`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mp3.c#L511) | Callback | min, size | `mp3` | `size` |
| `mp4` | Boundary | [`mov`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mov.c#L537) | Callback | min, size | `mov` | `size` |
| `mp4` | Boundary | [`mov_aux`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mov.c#L246) | Callback | min, size | `mov` | `size` |
| `mpg` | Boundary | [`mpg4_ElemVideo`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mpg.c#L378) | Callback | — | `mpg` | `size` |
| `mpg` | Boundary | [`mpg_Pack`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mpg.c#L229) | Callback | — | `mpg` | `size` |
| `mpg` | Boundary | [`mpg_Sequence`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mpg.c#L341) | Callback | — | `mpg` | `size` |
| `mpg` | Boundary | [`mpg_System`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mpg.c#L297) | Callback | — | `mpg` | `size` |
| `mpl` | Mixed | [`mpl`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mpl.c#L52) | Header | — | — | — |
| `mrw` | Boundary | [`mrw`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mrw.c#L82) | Callback | size | `size` | `size` |
| `msa` | Boundary | [`msa`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_msa.c#L60) | Callback | size | `size` | `size` |
| `mus` | Boundary | [`mus`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mus.c#L65) | Callback | min | — | `mus` |
| `mxf` | Boundary | [`mxf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mxf.c#L139) | Callback | size | `mxf` | `size` |
| `myi` | Mixed | [`myisam`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mysql.c#L54) | Header | — | — | — |
| `myi` | Mixed | [`mysql`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_mysql.c#L70) | Header | — | — | — |
| `myo` | Boundary | [`myo`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_myo.c#L52) | Callback | size | `size` | `size` |
| `nd2` | Mixed | [`nd2`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_nd2.c#L54) | Header | — | — | — |
| `nds` | Mixed | [`nds`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_nds.c#L73) | Minimum | min | — | — |
| `nes` | Boundary | [`nes`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_nes.c#L61) | Callback | min, size | `size` | `size` |
| `njx` | Boundary | [`njx`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_njx.c#L66) | Callback | — | — | `njx` |
| `nk2` | Boundary | [`nk2`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_nk2.c#L268) | Callback | — | — | `nk2` |
| `nsf` | Estimate | [`nsf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_nsf.c#L53) | Header | — | — | — |
| `oci` | Boundary | [`oci`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_oci.c#L110) | Callback | — | `oci` | `size` |
| `ogg` | Boundary | [`ogg`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ogg.c#L137) | Callback | size | `ogg` | `size` |
| `one` | Boundary | [`one`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_one.c#L53) | Callback | min, size | `size` | `size` |
| `orf` | Mixed | [`orf_IIRO`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_orf.c#L68) | Callback | — | — | `tiff_le` |
| `orf` | Mixed | [`orf_IIRS`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_orf.c#L53) | Header | — | — | — |
| `pa` | Boundary | [`pa`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_pa.c#L58) | Callback | size | `size` | `size` |
| `paf` | Estimate | [`paf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_paf.c#L55) | Header | — | — | — |
| `pap` | Estimate | [`pap`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_pap.c#L53) | Header | — | — | — |
| `par2` | Boundary | [`par2`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_par2.c#L141) | Callback | min | `par2` | `size` |
| `pcap` | Boundary | [`pcap`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_pcap.c#L52) | Header | — | — | — |
| `pcb` | Estimate | [`pcb`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_pcb.c#L52) | Minimum | min | — | — |
| `pct` | Mixed | [`pct`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_pct.c#L111) | Callback | min | — | `pct` |
| `pcx` | Boundary | [`pcx`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_pcx.c#L87) | Header | — | — | — |
| `pdb` | Boundary | [`pdb`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_pdb.c#L114) | Callback | min | `pdb81`, `pdb82` | — |
| `pdf` | Boundary | [`pdf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_pdf.c#L506) | Callback | size | `size` | `pdf`, `pdf_and_size` |
| `pds` | Estimate | [`pds`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_pds.c#L52) | Header | — | — | — |
| `pf` | Boundary | [`pf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_pf.c#L103) | Callback | size | `size` | `size` |
| `pfx` | Boundary | [`pfx`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_pfx.c#L75) | Callback | size | `size` | `size` |
| `plist` | Mixed | [`plist`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_plist.c#L56) | Header | — | — | — |
| `plr` | Boundary | [`plr`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_plr.c#L52) | Callback | size | `size` | `size` |
| `plt` | Estimate | [`plt`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_plt.c#L52) | Header | — | — | — |
| `png` | Boundary | [`jng`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_png.c#L265) | Callback | min, size | `png` | `size` |
| `png` | Boundary | [`mng`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_png.c#L294) | Callback | min, size | `mng` | `size` |
| `png` | Boundary | [`png`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_png.c#L323) | Callback | min, size | `png` | `png` |
| `pnm` | Boundary | [`pbm`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_pnm.c#L54) | Header | — | — | — |
| `pnm` | Boundary | [`pgm`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_pnm.c#L72) | Header | — | — | — |
| `pnm` | Boundary | [`ppm`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_pnm.c#L90) | Header | — | — | — |
| `prc` | Mixed | [`prc`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_prc.c#L70) | Header | — | — | — |
| `prd` | Estimate | [`prd`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_prd.c#L53) | Header | — | — | — |
| `prt` | Boundary | [`prt`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_prt.c#L68) | Callback | — | — | `prt` |
| `ps` | Boundary | [`ps`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ps.c#L97) | Callback | min | `ps` | `ps` |
| `psb` | Boundary | [`psb`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_psb.c#L216) | Callback | min, size | `psb_skip_color_mode` | `size_min` |
| `psd` | Boundary | [`psd`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_psd.c#L205) | Callback | min, size | `psd_skip_color_mode` | `size_min` |
| `psf` | Boundary | [`psf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_psf.c#L52) | Callback | size | `size` | `size` |
| `psp` | Boundary | [`psp`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_psp.c#L89) | Callback | size | `psp` | `size` |
| `pst` | Mixed | [`dbx`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_pst.c#L59) | Callback | size | `size` | `size` |
| `pst` | Mixed | [`pst`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_pst.c#L125) | Callback | size | `size` | `size` |
| `pst` | Mixed | [`wab`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_pst.c#L108) | Header | — | — | — |
| `ptb` | Estimate | [`ptb`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ptb.c#L53) | Header | — | — | — |
| `ptf` | Estimate | [`ptf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ptf.c#L53) | Header | — | — | — |
| `pyc` | Mixed | [`pyc`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_pyc.c#L62) | Header | — | — | — |
| `pzf` | Boundary | [`pzf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_pzf.c#L69) | Callback | — | — | `pzf` |
| `pzh` | Estimate | [`pzh`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_pzh.c#L82) | Minimum | min | — | — |
| `qbb` | Mixed | [`qbb`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_qbb.c#L137) | Callback | size | `size` | `size` |
| `qbb` | Mixed | [`qbw`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_qbb.c#L191) | Callback | size | `size` | `size` |
| `qbb` | Mixed | [`qbw2`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_qbb.c#L215) | Header | — | — | — |
| `qdf` | Estimate | [`qdf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_qdf.c#L55) | Header | — | — | — |
| `qkt` | Mixed | [`qkt`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_qkt.c#L52) | Header | — | — | — |
| `qxd` | Estimate | [`qxd`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_qxd.c#L52) | Minimum | min | — | — |
| `qxd` | Estimate | [`qxp`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_qxd.c#L68) | Minimum | min | — | — |
| `r3d` | Mixed | [`r3d`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_r3d.c#L144) | Callback | — | `r3d` | `size` |
| `r3d` | Mixed | [`r3d_v2`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_r3d.c#L175) | Header | — | — | — |
| `ra` | Boundary | [`ra`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ra.c#L97) | Callback | size | `size` | `size` |
| `raf` | Boundary | [`raf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_raf.c#L71) | Callback | size | — | `size_min` |
| `rar` | Boundary | [`rar15fmt`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_rar.c#L69) | Callback | min | — | `rar15fmt` |
| `rar` | Boundary | [`rar50fmt`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_rar.c#L101) | Callback | min | — | `rar50fmt` |
| `raw` | Estimate | [`raw`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_raw.c#L52) | Header | — | — | — |
| `rdc` | Mixed | [`rdc`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_rdc.c#L52) | Header | — | — | — |
| `reg` | Mixed | [`reg_9x`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_reg.c#L81) | Minimum | min | — | — |
| `reg` | Mixed | [`reg_nt`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_reg.c#L124) | Minimum | min | — | — |
| `res` | Mixed | [`res`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_res.c#L52) | Header | — | — | — |
| `rfp` | Estimate | [`rfp`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_rfp.c#L52) | Header | — | — | — |
| `riff` | Boundary | [`riff`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_riff.c#L442) | Callback | size | `avi`, `avi_stream`, `size` | `avi`, `size`, `size_max` |
| `riff` | Boundary | [`rifx`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_riff.c#L505) | Callback | size | — | `size_min` |
| `rm` | Boundary | [`rm`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_rm.c#L63) | Header | — | — | — |
| `rns` | Estimate | [`rns`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_rns.c#L52) | Header | — | — | — |
| `rpm` | Mixed | [`rpm`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_rpm.c#L85) | Minimum | min | — | — |
| `rvl` | Estimate | [`rvl`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_rvl.c#L53) | Minimum | min | — | — |
| `rw2` | Mixed | [`rw2`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_rw2.c#L55) | Callback | — | — | `tiff_le` |
| `rx2` | Boundary | [`rx2`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_rx2.c#L60) | Callback | size | `size` | `size` |
| `sav` | Mixed | [`spss`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_spss.c#L52) | Header | — | — | — |
| `save` | Estimate | [`save`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_save.c#L52) | Header | — | — | — |
| `sdsk` | Estimate | [`sdsk`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_sdsk.c#L52) | Minimum | min | — | — |
| `sdw` | Estimate | [`sdw`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_sdw.c#L50) | Header | — | — | — |
| `ses` | Estimate | [`ses`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ses.c#L53) | Header | — | — | — |
| `sgcta` | Estimate | [`sgcta`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_sgcta.c#L52) | Header | — | — | — |
| `shn` | Estimate | [`shn`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_shn.c#L52) | Header | — | — | — |
| `shp` | Boundary | [`shp`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_shp.c#L99) | Callback | min, size | `size` | `size` |
| `sib` | Estimate | [`sib`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_sib.c#L52) | Header | — | — | — |
| `sit` | Estimate | [`sit`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_sit.c#L53) | Header | — | — | — |
| `sit` | Estimate | [`stuffit`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_stu.c#L53) | Header | — | — | — |
| `skd` | Estimate | [`skd`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_skd.c#L51) | Header | — | — | — |
| `skp` | Estimate | [`skp`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_skp.c#L52) | Header | — | — | — |
| `snag` | Boundary | [`snag`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_snag.c#L63) | Callback | min | — | `snag` |
| `snz` | Estimate | [`snz`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_txt.c#L1467) | Callback | min | `txt` | `size` |
| `sp3` | Boundary | [`sp3`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_sp3.c#L131) | Callback | min, size | `size` | `size` |
| `sparseimage` | Mixed | [`filevault`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_filevault.c#L52) | Header | — | — | — |
| `spe` | Boundary | [`spe`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_spe.c#L280) | Callback | min, size | `size` | `size` |
| `spf` | Boundary | [`spf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_spf.c#L122) | Callback | — | — | `spf` |
| `sqlite` | Boundary | [`sqlite`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_sql.c#L82) | Callback | min, size | `size` | `size` |
| `sqm` | Estimate | [`sqm`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_sqm.c#L52) | Header | — | — | — |
| `steuer2014` | Estimate | [`steuer`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_steuer2014.c#L74) | Header | — | — | — |
| `stl` | Boundary | [`stl`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_stl.c#L55) | Callback | size | `size` | `size` |
| `studio` | Boundary | [`studio`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_studio.c#L61) | Callback | min, size | `size` | `size` |
| `swf` | Boundary | [`swf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_swf.c#L218) | Callback | size | `size` | `size` |
| `swf` | Boundary | [`swfc`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_swf.c#L132) | Callback | size | `size` | `size_max` |
| `swf` | Boundary | [`swfz`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_swf.c#L265) | Callback | size | `size` | `size_max` |
| `tar` | Boundary | [`tar`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_tar.c#L117) | Minimum | min | — | — |
| `tax` | Estimate | [`tax`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_tax.c#L53) | Header | — | — | — |
| `tg` | Estimate | [`tg`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_tg.c#L52) | Header | — | — | — |
| `tib` | Mixed | [`tib`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_tib.c#L147) | Header | — | — | — |
| `tib` | Mixed | [`tib2`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_tib.c#L161) | Callback | — | `tib2` | `tib2` |
| `tif` | Boundary | [`tiff_be`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_tiff_be.c#L797) | Callback | — | — | `tiff_be` |
| `tif` | Boundary | [`tiff_le`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_tiff_le.c#L801) | Callback | — | — | `tiff_le` |
| `tivo` | Boundary | [`tivo`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_tivo.c#L68) | Callback | — | — | `tivo` |
| `torrent` | Boundary | [`torrent`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_torrent.c#L53) | Header | — | — | — |
| `tph` | Boundary | [`tph`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_tph.c#L70) | Callback | — | — | `tph` |
| `tpl` | Estimate | [`tpl`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_tpl.c#L52) | Header | — | — | — |
| `ts` | Boundary | [`m2t`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_m2ts.c#L260) | Callback | min, size | `ts_188` | `size_max` |
| `ts` | Boundary | [`m2ts`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_m2ts.c#L203) | Callback | min, size | `ts_192` | `size_max` |
| `ttf` | Boundary | [`ttf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_ttf.c#L93) | Callback | size | `size` | `size` |
| `txt` | Mixed | [`txt`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_txt.c#L1649) | Callback | size | `html`, `txt` | `emlx`, `size` |
| `tz` | Mixed | [`tz`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_tz.c#L56) | Header | — | — | — |
| `v2i` | Estimate | [`v2i`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_v2i.c#L53) | Header | — | — | — |
| `vault` | Boundary | [`vault`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_vault.c#L88) | Callback | — | `vault` | `size` |
| `vdi` | Boundary | [`vdi`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_vdi.c#L91) | Callback | min, size | `size` | `size` |
| `vdj` | Estimate | [`vdj`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_vdj.c#L52) | Header | — | — | — |
| `veg` | Boundary | [`veg`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_veg.c#L53) | Callback | size | `size` | `size` |
| `vfb` | Boundary | [`vfb`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_vfb.c#L61) | Callback | — | — | `vfb` |
| `vib` | Estimate | [`vib`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_vib.c#L52) | Header | — | — | — |
| `vmdk` | Mixed | [`vmdk3`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_vmdk.c#L88) | Minimum | min | — | — |
| `vmdk` | Mixed | [`vmdk4`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_vmdk.c#L113) | Minimum | min | — | — |
| `vmg` | Boundary | [`vmg`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_vmg.c#L69) | Callback | — | — | `vmg` |
| `wad` | Boundary | [`wad`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_wad.c#L61) | Minimum | min | — | — |
| `wallet` | Estimate | [`wallet`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_wallet.c#L52) | Header | — | — | — |
| `wdp` | Boundary | [`wdp`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_wdp.c#L55) | Callback | — | — | `tiff_le` |
| `wee` | Boundary | [`wee`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_wee.c#L68) | Callback | — | — | `wee` |
| `wim` | Boundary | [`wim`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_wim.c#L105) | Callback | size | `size` | `size` |
| `win` | Estimate | [`win`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_win.c#L80) | Callback | — | `win` | `size` |
| `wks` | Mixed | [`wk4`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_wks.c#L63) | Header | — | — | — |
| `wks` | Mixed | [`wks`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_wks.c#L78) | Header | — | — | — |
| `wld` | Mixed | [`wld`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_wld.c#L77) | Header | — | — | — |
| `wmf` | Boundary | [`wmf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_wmf.c#L93) | Callback | size | `size` | `size` |
| `wmf` | Boundary | [`wmf_placeable`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_wmf.c#L115) | Callback | size | `size` | `size` |
| `wnk` | Estimate | [`wnk`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_wnk.c#L52) | Header | — | — | — |
| `woff` | Boundary | [`woff`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_woff.c#L71) | Callback | size | `size` | `size` |
| `wpb` | Estimate | [`wpb`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_wpb.c#L52) | Header | — | — | — |
| `wpd` | Boundary | [`wpd`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_wpd.c#L68) | Callback | min, size | `size` | `size` |
| `wtv` | Boundary | [`wtv`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_wtv.c#L53) | Callback | size | `size` | `size` |
| `wv` | Boundary | [`wv`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_wv.c#L121) | Callback | min | `wv` | `size` |
| `x3f` | Mixed | [`x3f`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_x3f.c#L70) | Minimum | min | — | — |
| `x3i` | Estimate | [`x3i`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_x3i.c#L52) | Minimum | min | — | — |
| `x4a` | Boundary | [`ysfc100`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_x4a.c#L99) | Callback | min | — | `x4a` |
| `xar` | Mixed | [`xar`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_xar.c#L67) | Minimum | min | — | — |
| `xcf` | Mixed | [`xcf`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_xcf.c#L65) | Header | — | — | — |
| `xfi` | Estimate | [`xfi`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_xfi.c#L52) | Header | — | — | — |
| `xfs` | Mixed | [`xfs_inode`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_xfs.c#L148) | Callback | — | `stopasap` | — |
| `xfs` | Mixed | [`xfs_sb`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_xfs.c#L55) | Callback | size | `size` | `size` |
| `xfs` | Mixed | [`header_save_xfs`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_xfs.c#L89) | Callback | min | `stopasap` | — |
| `xm` | Boundary | [`xm`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_xm.c#L275) | Callback | min | — | `xm` |
| `xml` | Estimate | [`xml`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_xml.c#L125) | Minimum | min | — | — |
| `xpt` | Boundary | [`xpt`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_xpt.c#L65) | Callback | min, size | `size` | `size` |
| `xsv` | Boundary | [`xsv`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_xsv.c#L53) | Callback | size | `size` | `size` |
| `xv` | Mixed | [`xv`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_xv.c#L55) | Header | — | — | — |
| `xz` | Boundary | [`xz`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_xz.c#L65) | Callback | min | — | `xz` |
| `z2d` | Estimate | [`z2d`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_z2d.c#L53) | Header | — | — | — |
| `zcode` | Estimate | [`zcode`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_zcode.c#L52) | Header | — | — | — |
| `zip` | Boundary | [`winzip`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_zip.c#L1439) | Callback | — | — | `zip` |
| `zip` | Boundary | [`zip`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_zip.c#L1357) | Callback | min | — | `zip` |
| `zpr` | Estimate | [`zpr`](https://github.com/cgsecurity/testdisk/blob/1656893508ab347212b9694e3fef40e6c26c3be4/src/file_zpr.c#L53) | Header | — | — | — |
