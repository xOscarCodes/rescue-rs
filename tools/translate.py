"""Regenerate src/translated/rules.rs from the trusted revision in NOTICE.

C is used only to evaluate registration constants and packed struct layouts.
Only reviewed callbacks are mapped to Rust. New upstream handlers must be
audited before they can become structural carvers.
"""
from pathlib import Path
import argparse
import json
import re
import subprocess
import tempfile

# Length = unsigned field * multiplier + addend. The last column specifies the
# smallest plausible file. Where upstream uses a struct, ask GCC for its layout.
# Nontrivial predicates and checked arithmetic live in translated.rs.
LENGTHS = {
    "1cd": ("Le32", "header_1cd.size", 4096, 0, 4096),
    "3ds": ("Le32", "chunk_3ds.next_chunk", 1, 0, 22),
    "aseprite": ("Le32", "aseprite_file_header.file_size", 1, 0, 144),
    "bin": ("Le32", "ticket_header.size", 1, 0, 65),
    "chm": ("Le64", 104, 1, 0, 112),
    "d2s": ("Le32", "d2s_header.size", 1, 0, 20),
    "dat": ("Le32", 28, 1, 0, 32),
    "dex": ("Le32", "dex_header.file_size", 1, 0, 112),
    "evtx": ("Le16", "evtx_header.ChunkCount", 65536, 4096, 4096),
    "fds": ("Byte", "fds_header.numsides", 65500, 16, 65516),
    "flp": ("Le32", "flp_header.len2", 1, 22, 23),
    "fm": ("Le64", "fm_header.size", 1, 12833, 12833),
    "fxp": ("Be32", "fxp_header.size", 1, 8, 60),
    "gi": ("Le64", "header_gi.size", 1, 20, 20),
    "hdr": ("Le32", "hdr_header.filesize", 1, 0, 28),
    "icc": ("Be32", 0, 1, 0, 128),
    "ifo": ("Be32", "ifo_hdr.ls_IFO", 2048, 2048, 2048),
    "itu": ("Le32", 8, 1, 0, 104),
    "lxo": ("Be32", "lxo_header.size", 1, 8, 12),
    "mb": ("Be32", "maya_header.size", 1, 8, 16),
    "msa": ("Le32", "msa_header.size", 1, 0, 20),
    "myo": ("Le32", 0, 1, 1, 2516),
    "one": ("Le32", 196, 1, 0, 200),
    "pa": ("Le64", "pa_header.size", 1, 70, 70),
    "pf": ("Le32", "pf_header.size", 1, 0, 84),
    "pfx": ("Be16", 2, 1, 4, 22),
    "psf": ("Be32", 28, 1, 272, 272),
    "rx2": ("Be32", "rx2_header.size", 1, 8, 16),
    "shp": ("Be32", "shp_header.size", 2, 0, 100),
    "stl": ("Le32", 80, 50, 84, 134),
    "studio": ("Le32", "silhouette_header.size", 1, 77, 77),
    "veg": ("Le32", 16, 1, 0, 20),
    "woff": ("Be32", "WOFFHeader.length", 1, 0, 44),
    "wpd": ("Le32", "wpd_hdr.documentSize", 1, 0, 24),
    "wtv": ("Le32", 92, 4096, 0, 4096),
    "xpt": ("Be32", "TypeLibHeader.file_length", 1, 0, 65),
}
FIXED = set("gct key plr xsv".split())
FOOTERS = set("""
    als arj asm axp bkf cwk drw dxf e01 frm gp2 gp5 hr9 lso mfa mfg
    mobi mus njx prt ps pzf rar tivo tph vfb vmg wee xz
""".split())
PARSERS = set("""
    a ab abr bld bpg clip dst elf emf evt fbx fcs fit fs hdf5 iso journal
    lnk mdp mrw nes oci par2 pcap psp pst qbb ra sp3 spe ttf vdi wad wim wmf
""".split())
# Other callbacks in these units have no reliable end, or a different format.
ONLY = {"dat": {"datIE"}, "mb": {"mb"}, "pst": {"pst", "dbx"}, "qbb": {"qbb", "qbw"}}

HOOK = r"""
#include <stdio.h>
#include <time.h>
#include <stdint.h>
#include <stddef.h>
#include "types.h"
#include "filegen.h"
void emit(const char *, unsigned, const void *, unsigned, file_stat_t *);
#define register_header_check(o,b,n,f,s) emit(#f,o,b,n,s)
void marker(const char *, const unsigned char *, unsigned, unsigned);
"""
MAIN = r"""
static const char *unit;
static void hex(const unsigned char *b, unsigned len) {
    for (unsigned i=0; i<len; ++i) printf("%02x", b[i]);
}
void emit(const char *fn,unsigned off,const void *b,unsigned n,file_stat_t *s) {
    const file_hint_t *h=s->file_hint;
    printf("head\t%s\t%s\t%s\t%u\t",unit,fn,h->extension,off);
    hex(b,n);
    printf("\t%llu\t%s\n",(unsigned long long)h->max_filesize,h->description);
}
void marker(const char *name,const unsigned char *b,unsigned n,unsigned extra) {
    printf("tail\t%s\t%s\t",unit,name);
    hex(b,n);
    printf("\t%u\n",extra);
}
int main(void) {
"""
FEATURES = """TIME_H SYS_TIME_H STDINT_H INTTYPES_H SYS_TYPES_H STRING_H
STDLIB_H UNISTD_H STRINGS_H LOCALTIME_R GMTIME_R FSEEKO STRPTIME"""


def extractor(name, source):
    """Register just this unit's signatures, without running disk parsers."""
    hint, = re.findall(r"const file_hint_t (file_hint_\w+)\s*=", source)
    code = [
        f'#include "file_{name}.c"',
        f"void collect_{name}(void) {{",
        f"file_stat_t s={{.file_hint=&{hint}}};",
        "(s.file_hint->register_header_check)(&s);",
    ]
    if name in LENGTHS:
        field_type, location, *_ = LENGTHS[name]
        if isinstance(location, str):
            struct, member = location.split(".")
            width = 1 if field_type == "Byte" else int(field_type[2:]) // 8
            code.append(f'_Static_assert(sizeof(((struct {struct} *)0)->{member}) == {width}, "changed width");')
            location = f"offsetof(struct {struct}, {member})"
        code.append(f'printf("offset\\t{name}\\t%zu\\n", (size_t){location});')
    if name in FOOTERS:
        for symbol, extra in re.findall(
            r"file_search_footer\(file_recovery, (\w+), sizeof\(\1\), ([^)]*)\);", source
        ):
            # Copy a local array declaration, or refer to its global definition.
            decl, = re.findall(
                rf'((?:static )?const unsigned char {symbol}\[\w+\]\s*=\s*(?:\{{[^}}]*\}}|"[^"]*");)',
                source, re.S,
            )
            code.append(f'{{ {decl} marker("{symbol}",{symbol},sizeof({symbol}),{extra}); }}')
    return "\n".join(code + ["}"])


def extract(src, names, folder):
    (folder / "hooks.h").write_text(HOOK)
    main = [MAIN]
    paths = []
    for name in names:
        unit = folder / f"probe_{name}.c"
        text = (src / f"file_{name}.c").read_text()
        unit.write_text(extractor(name, text))
        paths.append(unit)
        main.append(f'extern void collect_{name}(void); unit="{name}"; collect_{name}();')
    (folder / "main.c").write_text("\n".join(main + ["return 0; }"]))
    subprocess.run([
        "gcc", "-I", src, "-include", "hooks.h", "-D_GNU_SOURCE",
        *["-DHAVE_" + f for f in FEATURES.split()],
        "-O1", "-ffunction-sections", "-fdata-sections", "-Wl,--gc-sections",
        *paths, "main.c", "-o", "probe",
    ], cwd=folder, check=True)
    lines = subprocess.check_output([folder / "probe"]).decode().splitlines()
    grouped = {n: {"head": [], "tail": [], "offset": []} for n in names}
    for line in lines:
        kind, name, *values = line.split("\t")
        grouped[name][kind].append(values)
    return grouped


def literal(data):
    return 'b"' + "".join(
        chr(c) if 32 <= c <= 126 and c not in (34, 92) else f"\\x{c:02x}" for c in data
    ) + '"'


def boundary(name, rows, callback, src):
    if name in FIXED:
        text = (src / f"file_{name}.c").read_text()
        size, = re.findall(r"file_recovery_new->calculated_file_size\s*=\s*(\d+);", text)
        return f"Fixed({size})"
    if name in FOOTERS:
        tails = [
            f"({literal(bytes.fromhex(data))}, {extra})"
            for symbol, data, extra in rows["tail"]
            if name != "rar" or symbol == callback + "_footer"
        ]
        if not tails:
            raise ValueError(f"No footer for {name}/{callback}")
        return f"Footer(&[{', '.join(tails)}])"
    if name in LENGTHS:
        kind, _, scale, add, minimum = LENGTHS[name]
        [offset], = rows["offset"]
        return f"Length({kind}, {offset}, {scale}, {add}, {minimum})"
    return f"Parse(parsers::{name})"


def signatures(name, callback, offset, magic):
    # Incorporate secondary checks in the automaton for noisy two-byte patterns.
    if name == "ab":
        return [(0, magic + bytes([variant, 0])) for variant in [0x0a, 0x1a]]
    if name == "3ds":
        return [(offset, magic + bytes(2))]
    if name == "qbb" and callback == "qbw":
        return [(96, b"MAUI")]
    return [(offset, magic)]


def translate(src):
    names = sorted(FIXED | FOOTERS | PARSERS | LENGTHS.keys())
    with tempfile.TemporaryDirectory() as tmp:
        units = extract(src, names, Path(tmp))
    out = [
        "// Generated by tools/translate.py from PhotoRec (see NOTICE).",
        "use super::{Boundary::*, Number::*, Rule, parsers};",
        "",
        "#[rustfmt::skip]",
        "pub(super) static RULES: &[Rule] = &[",
    ]
    keys = set()
    count = 0
    for name, rows in units.items():
        before = count
        for fn, key, off, data, limit, description in rows["head"]:
            callback = fn.removeprefix("&header_check_")
            if name in ONLY and callback not in ONLY[name]:
                continue
            key = key.lower()
            if not re.fullmatch("[a-z0-9]{1,16}", key):
                raise ValueError(f"unexpected key {key}")
            desc = json.dumps(description, ensure_ascii=False)
            kind = boundary(name, rows, callback, src)
            out.append(f"    // file_{name}.c, {fn.lstrip('&')}")
            for offset, magic in signatures(name, callback, int(off), bytes.fromhex(data)):
                out.append(f'    Rule {{ key: "{key}", description: {desc}, offset: {offset},')
                out.append(f'           magic: {literal(magic)}, max: {limit}, boundary: {kind} }},')
                count += 1
                keys.add(key)
        if before == count:
            raise ValueError(f"No registrations for {name}")
    print(f"{len(names)} modules, {len(keys)} families, {count} signatures")
    return "\n".join(out + ["];", ""])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkout", type=Path)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    content = translate(args.checkout.resolve() / "src")
    dest = Path(__file__).resolve().parents[1] / "src/translated/rules.rs"
    if args.check:
        if dest.read_text() != content:
            raise SystemExit(f"Regenerate {dest}")
    else:
        dest.write_text(content)
