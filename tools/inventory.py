#!/usr/bin/env python3
"""Audit PhotoRec registrations and generate docs/formats.md and docs/callbacks.md.

Requires Python 3.9 or later. No upstream program is built or executed.
Run the Rust CLI built from this source tree. Its JSON exposes keys and
flags but omits individual signatures. See NOTICE for the source revision.
"""

import argparse
import ast
from collections import Counter, defaultdict
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys

if __package__:
    from . import callbacks
else:
    import callbacks

ROOT = Path(__file__).resolve().parents[1]
SRC = ROOT / "src"
DOC = ROOT / "docs" / "formats.md"
CHECKS = DOC.with_name("callbacks.md")
LIST_SHA256 = "b120f9b4f4d3183a29afa65073a832b9655040fb8c0f80a99b314f7600bab05a"
EXTRA_KEYS = set("aac jp2 qoi rtf tga".split())

# Reviewed return paths. A CLI boolean cannot describe a probe that can return
# either a structural extent or an estimate. Review these when changing probes.
MIXED = set("ecryptfs exe fasttxt fh5 gpg lz orf pct plist r3d rpm tib txt xfs".split())
ESTIMATED_VARIANTS = set("dat drw mb pst qbb".split())
# Additional readers in src/boundaries.rs refine older dispatch groups.
# Add keys to the appropriate set, e.g. set("foo bar".split()). Keep CLI
# structured true for boundary-only probes and false for mixed probes here.
BOUNDARY_PROBES = set()
MIXED_PROBES = set("""
    apple binvox cp it kdbx mat plist xar reg ibd myi sparseimage vmdk hds cow xfs
    3dm acb asl csh db dcm dsstore dta dvi sav tz wks xcf x3f nd2 pct orf rw2 r3d
    pyc prc exe nds http bdm cpi mpl ess wld rdc qkt xv res maxis gpx mdf ldf dump
""".split())
STRUCTURAL = {
    "archive": "ace axx bac bz2 class jks jsonlz4 lzh lzo torrent",
    "remain": "bvr che crw dad dv fits hdf idx indd mdat mig mlv mxf nk2 pdb snag spf vault",
    "technical": "wdp x4a xm",
    "textvol": "dbf ext2 fat gsm",
}
LINKS = {
    "formats": "../src/formats/mod.rs",
    "tga": "identify.md#tga-images",
    "extra": "../src/extra.rs",
    "headers": "../src/headers.rs",
    "boundaries": "../src/boundaries.rs",
    "media": "media.md",
    "translated": "translated.md",
    "technical": "technical.md",
    "archive": "archive.md",
    "remain": "remain.md",
    "textvol": "textvol.md",
}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def compare_sets(actual, expected, label):
    require(actual == expected, f"{label} differ. Missing {sorted(expected - actual)}, "
            f"unexpected {sorted(actual - expected)}")


def registrations(checkout):
    """Join by both filename and C extension. Neither is unique on its own."""
    src = checkout / "src"
    listing = (src / "file_list.c").read_text(encoding="utf8")
    require(hashlib.sha256(listing.encode()).hexdigest() == LIST_SHA256,
            "file_list.c differs from the reference revision in NOTICE")
    ids = re.findall(r"\.file_hint\s*=\s*&file_hint_(\w+)", listing)
    require(len(ids) == len(set(ids)), "duplicate hint in file_list.c")
    rows = json.loads((SRC / "signatures.json").read_text(encoding="utf8"))
    require(len(rows) == 790, "expected 790 registrations at the revision in NOTICE")
    hints = {}
    for name in sorted({r["source"] for r in rows} | {"file_sig.c"}):
        require(re.fullmatch(r"file_\w+\.c", name), f"invalid source {name}")
        text = (src / name).read_text(encoding="utf8", errors="replace")
        for hint, body in re.findall(
                r"^const file_hint_t file_hint_(\w+)\s*=\s*\{([^}]+)\}", text, re.M):
            fields = dict(re.findall(r"\.(\w+)\s*=\s*([^,]+)", body))
            identity = name, fields["extension"].strip('"')
            require(identity not in hints, f"ambiguous C hint {identity}")
            hints[identity] = hint, fields["recover"] == "1", fields["enable_by_default"] == "1"
    compare_sets({h[0] for h in hints.values()}, set(ids), "C hint declarations")
    for row in rows:
        identity = row["source"], row["hint"]
        require(identity in hints, f"unknown C extension {identity}")
        hint, recover, enabled = hints[identity]
        require((recover, enabled) == (row["recover"], row["default"]),
                f"registration flags differ for {hint}")
        require(0 <= row["offset"] and bytes.fromhex(row["hex"]), f"invalid magic for {hint}")
        row["id"] = hint
    compare_sets({r["id"] for r in rows}, set(ids) - {"sig"}, "static hints")
    return rows


def formats(executable, extended):
    command = [executable.resolve(), "formats", "--json"]
    if extended:
        command.append("--extended")
    entries = json.loads(subprocess.check_output(command))
    result = {e["extension"]: e for e in entries}
    require(len(result) == len(entries), f"duplicate format in {command}")
    require(all(type(e["structured"]) is bool for e in entries), "missing structured flag")
    return result


# These small Rust tables use plain tuples or generated Rule records. Only
# parse literal data. The offset and magic comparison says nothing about
# whether later validation accepts the same candidates as PhotoRec.
BYTE_STRING = r'b"(?:\\.|[^"\\])*"'
TRIPLE = rf'\(\s*"(\w+)",\s*(\d+),\s*({BYTE_STRING})\s*\)'


def table(file, marker):
    text = (SRC / file).read_text(encoding="utf8")
    body = text.split(marker, 1)[1].split("= &[", 1)[1]
    return re.split(r"\n\s*\];", body, 1)[0]


def rust_patterns():
    patterns = defaultdict(list)
    variants = defaultdict(list)
    modules = {}

    def add(module, key, offset, magic):
        if module == "variants":
            require(key in modules, f"unexpected additional variant key {key}")
            target = variants
        else:
            require(modules.setdefault(key, module) == module, f"ambiguous parser for {key}")
            target = patterns
        target[key].append((int(offset), ast.literal_eval(magic)))

    for key, offset, magic in re.findall(TRIPLE, table("formats/mod.rs", "let patterns:")):
        add("formats", key, offset, magic)
    for key, offset, magic in re.findall(TRIPLE, table("tga.rs", "const RULES:")):
        add("tga", key, offset, magic)
    for key, magic in re.findall(rf'\(\s*"(\w+)",\s*({BYTE_STRING}),', table("extra.rs", "const RULES:")):
        add("extra", key, 0, magic)
    media = table("media.rs", "const RULES:")
    for key, values in re.findall(r'\(\s*"(\w+)",\s*"[^"]*",\s*&\[(.*?)\]', media, re.S):
        for magic in re.findall(BYTE_STRING, values):
            add("media", key, 4 if key == "m2ts" else 0, magic)
    translated = table("translated/rules.rs", "static RULES:")
    rule = rf'Rule \{{ key: "(\w+)",[^\n]*offset: (\d+),\s+magic: ({BYTE_STRING}),'
    for key, offset, magic in re.findall(rule, translated):
        add("translated", key, offset, magic)

    catalog = (SRC / "catalog.rs").read_text(encoding="utf8")
    rules = table("variants.rs", "const RULES:")
    for key, offset, magic in re.findall(TRIPLE, rules):
        add("variants", key, offset, magic)
    require(sum(map(len, variants.values())) == len(re.findall(r'^\s*\(\s*"', rules, re.M))
            and ESTIMATED_VARIANTS <= variants.keys(),
            "review additional variant registrations")
    counts = Counter()
    for key, values in patterns.items():
        counts[modules[key]] += len(values)
    require(counts == {"formats": 13, "extra": 10, "media": 49, "translated": 122, "tga": 4},
            f"review Rust signature tables {counts}")

    # Other keys come straight from signatures.json. Extract the groups that
    # have specialized handlers rather than hardcoding their membership twice.
    for choices, module in re.findall(
            r'if matches!\(\s*key,\s*([^)]+)\)\s*\{\s*return (\w+)::probe\(key, v\);', catalog):
        if module == "boundaries":
            continue
        for key in re.findall(r'"(\w+)"', choices):
            require(key not in modules, f"duplicate dispatch for {key}")
            modules[key] = module
    for module, keys in STRUCTURAL.items():
        require(all(modules.get(k) == module for k in keys.split()), f"review {module} dispatch")
    overrides = BOUNDARY_PROBES | MIXED_PROBES
    require(not BOUNDARY_PROBES & MIXED_PROBES and not overrides & patterns.keys(),
            "ambiguous boundaries.rs classifications")
    if overrides:
        source = (SRC / "boundaries.rs").read_text(encoding="utf8")
        require(all(f'"{k}"' in source for k in overrides), "review boundaries.rs dispatch")
        modules.update(dict.fromkeys(overrides, "boundaries"))
    return patterns, variants, modules


def relation(row, patterns, variants, keys):
    if not row["recover"]:
        return "non-recovery"
    key = row["key"]
    if key not in keys:
        return "disabled"
    if key not in patterns:
        return "same"
    if key == "ttf":
        # translated::signatures expands the five-byte prefix with 255 tuples.
        return "longer"
    magic = bytes.fromhex(row["hex"])
    values = [m for pos, m in patterns[key] + variants.get(key, []) if pos == row["offset"]]
    if magic in values:
        return "same"
    if any(magic.startswith(m) for m in values):
        return "shorter"
    if any(m.startswith(magic) for m in values):
        return "longer"
    return "different"


def audit(executable, rows):
    default = formats(executable, False)
    full = formats(executable, True)
    require(default.items() <= full.items(), "catalog entries changed between modes")
    recovery = {r["key"] for r in rows if r["recover"]}
    compare_sets(set(full), recovery | EXTRA_KEYS, "CLI and registration keys")
    patterns, variants, modules = rust_patterns()
    boundaries = set(patterns) | {key for group in STRUCTURAL.values() for key in group.split()}
    boundaries = (boundaries - MIXED_PROBES) | BOUNDARY_PROBES
    mixed = (MIXED - BOUNDARY_PROBES) | MIXED_PROBES | (ESTIMATED_VARIANTS & variants.keys())
    require(modules.keys() <= full.keys() and mixed <= modules.keys(), "review key dispatch")
    compare_sets({k for k, f in full.items() if f["structured"]}, boundaries,
                 "CLI structured flags and reviewed probes")
    require(default.keys() <= boundaries, "unclassified default probe")
    for key, info in full.items():
        info["module"] = modules.get(key, "headers")
        info["end"] = "Mixed" if key in mixed else "Boundary" if key in boundaries else "Estimate"
        info["mode"] = "Default" if key in default else "Extended"
    for r in rows:
        r["default_trigger"] = relation(r, patterns, {}, default)
        r["extended_trigger"] = relation(r, patterns, variants, full)
        r["key_end"] = full[r["key"]]["end"] if r["recover"] else None
    return full, variants


# Clarify combined selectors and overly broad source descriptions.
DESCRIPTIONS = {
    "accdb": "Microsoft Access database",
    "afdesign": "Affinity Designer",
    "all": "Cubase song (.all)",
    "bdm": "AVCHD index",
    "dat": "Internet Explorer cache, history and account data",
    "db": "DB and little-endian Berkeley DB",
    "dbf": "dBASE III",
    "drw": "Pro/ENGINEER and Designer drawings",
    "dump": "Unix dump and PostgreSQL binary dump",
    "elf": "Executable and Linkable Format",
    "ext2": "ext2/3/4 volume image",
    "fasttxt": "Text with named headers, including XML and RTF",
    "fat": "FAT12/16/32 volume image",
    "mb": "Maya and Maya Personal Learning Edition",
    "mdat": "Standalone QuickTime media data",
    "mdb": "Microsoft Access database",
    "mpl": "AVCHD playlist",
    "nes": "Nintendo Entertainment System ROM image",
    "png": "PNG, JNG and MNG images",
    "pnm": "Binary and ASCII Netpbm images",
    "pst": "Outlook PST, DBX and WAB",
    "qbb": "QuickBooks QBB, QBMB and QBW",
    "riff": "RIFF media and RIFX After Effects projects",
    "sit": "Mikron image and StuffIt archive",
    "txt": "Prose, source code, scripts and mail",
    "xfs": "XFS metadata",
    "xml": "Symantec GETRS encrypted container",
}


def key_list(keys):
    return ", ".join(f"`{k}`" for k in sorted(keys))


def render(full, variants, rows, revision):
    static = {r["id"] for r in rows}
    recovery = [r for r in rows if r["recover"]]
    by_key = defaultdict(Counter)
    excluded = {}
    for r in rows:
        if r["recover"]:
            by_key[r["key"]][r["id"]] += 1
        else:
            excluded[r["id"]] = r
    default = {k for k, f in full.items() if f["mode"] == "Default"}
    extra = full.keys() - default
    counts = Counter(f["end"] for f in full.values())
    flags = sum(f["structured"] for f in full.values())
    modes = [Counter(r[f"{mode}_trigger"] for r in rows) for mode in ("default", "extended")]
    c_optin = {r["key"] for r in recovery if not r["default"]}
    callback_count = len({(r["source"], r["callback"]) for r in rows})
    c_checks = {r["key"] for r in recovery if r["upstream"]["evidence"] == "Callback"}
    estimated = {k for k, info in full.items() if info["end"] == "Estimate"}
    lines = [f"""# PhotoRec format inventory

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
| Default | {len(default)} | 0 | 0 | {len(default)} |
| With `--extended` | {counts['Boundary']} | {counts['Mixed']} | {counts['Estimate']} | {len(full)} |

- **Boundary** uses format evidence such as a fixed size, length, record sequence, footer or checksum. Valid lengths can describe damaged content. A record walk can end at a valid prefix or join adjacent streams.
- **Mixed** uses a boundary for some variants and estimates others. Built-in estimates require `--extended`. Check the `integrity` of each finding. The CLI’s `structured` flag is true for {flags} keys in the extended catalog and cannot distinguish every mixed case.
- **Estimate** relies on a header and sometimes secondary checks. Rescue usually caps estimates at 16 MiB, with format-specific exceptions. It can shorten estimates at a later accepted start, the selected range or another limit. Expect false positives, truncated files and unrelated trailing bytes.

`--extended` adds {len(extra)} keys and can change the variants accepted under a default key.
`--partial` separately retains some candidates when a parser runs out of bytes.
The counts exclude partial results, user signatures and [fragment searches](fragments.md).
The [recovery guide](guide.md#tune-carving) covers scan limits and output verification.

## Comparison with PhotoRec

The [upstream list](https://github.com/cgsecurity/testdisk/blob/{revision}/src/file_list.c)
at `{revision}` has {len(static) + 1} hints, including the runtime `sig` loader.
The [registration data](../src/signatures.json) covers the other {len(static)} hints with
{len(rows)} rows and {callback_count} distinct source and callback pairs. Repeated signatures for
a single reader count separately. For example, `txt` accounts for {sum(by_key['txt'].values())} rows.

Of these, {len(recovery)} rows belong to {len(static) - len(excluded)} recovery hints. They map to {len(by_key)} keys.
Four keys each combine two upstream hints ({key_list(k for k, ids in by_key.items() if len(ids) > 1)}).
Rescue also exposes {key_list(EXTRA_KEYS)} as separate selectors. Some overlap
existing families, such as `rtf` with `fasttxt` and `jp2` with `mov` in PhotoRec.
Upstream enables a different set by default. Its opt-in recovery hints map to
{key_list(c_optin)}. Of these, Rescue enables {key_list(c_optin & default)} by default.

### Upstream end checks

For {len(estimated - c_checks)} of the {len(estimated)} estimate-only keys, PhotoRec’s registered
headers assign neither a data check nor a final file check. Some still
set minimum sizes. For {key_list(estimated & c_checks)}, PhotoRec assigns checks
that can validate a prefix, impose bounds or stop on a heuristic.
The [callback inventory](callbacks.md) compares the evidence for each header,
including mixed families and variants sharing the same C source.

### Search patterns

Each PhotoRec registration is counted once per mode. The comparison uses
the **same key and offset** for identical and prefix matches. A shorter Rust prefix
can start more probes, while a longer one can miss variants. Even identical starts
can have different validation, size limits, naming, timestamps and recovery results.

| Rust search trigger for a PhotoRec registration | Default | With `--extended` |
| --- | ---: | ---: |"""]
    for status, label in [
        ("same", "Same bytes and offset"),
        ("shorter", "Shorter prefix"),
        ("longer", "Longer prefix"),
        ("different", "Different start or missing pattern"),
        ("disabled", "Key disabled"),
        ("non-recovery", "Non-recovery hint"),
    ]:
        lines.append(f"| {label} | {modes[0][status]} | {modes[1][status]} |")
    lines.append(f"| **Total** | **{len(rows)}** | **{len(rows)}** |")
    for status, label in [("shorter", "Shorter"), ("longer", "Longer")]:
        keys = {r["key"] for r in recovery if r["extended_trigger"] == status}
        lines.append(f"\n{label} prefixes in extended mode occur under {key_list(keys)}.")
    alternate = {r["key"] for r in recovery if r["extended_trigger"] == "different"}
    require(alternate == {"qbb"}, f"review alternate or missing triggers {sorted(alternate)}")
    lines.append(f"""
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

[Additional variants](../src/variants.rs) use {sum(map(len, variants.values()))} extended triggers under
{key_list(variants)}. In particular, `drw` uses the Pro/ENGINEER
footer by default. Designer DRW, Windows Address Book, Maya MPLE, Sybase QBW and
the extra DAT variants have estimated ends in extended mode. Extended mode also
adds JNG and MNG, ASCII Netpbm, additional QuickTime starts, RIFX with `Egg!`,
single-page Ogg, additional PCX headers and the WinZip `PK00` prefix.

A standalone `mdat` can lack playback metadata. Estimates cannot recreate
original sizes reliably. See the [format notes](media.md) for reader limits.
This comparison does not execute the C callbacks or establish behavioral parity.

### Hints without a built-in recovery key

These {len(excluded)} hints have `recover=0`. Their {modes[1]['non-recovery']} registrations are excluded from carving.
The `dir` hint shares a label with the separate `fat` volume-image reader.

| PhotoRec ID | C extension | Rows | Purpose |
| --- | --- | ---: | --- |""")
    for hint, row in sorted(excluded.items()):
        count = sum(r["id"] == hint for r in rows)
        lines.append(f"| `{hint}` | `{row['hint']}` | {count} | {row['description']} |")
    lines.append("""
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
| --- | --- | --- | --- | --- |""")
    for key, info in sorted(full.items()):
        ids = ", ".join(f"`{hint}` ({n})" for hint, n in sorted(by_key[key].items()))
        name = DESCRIPTIONS.get(key, info["description"]).replace("|", "\\|")
        link = LINKS[info["module"]]
        lines.append(f"| `{key}` | {info['mode']} | [{info['end']}]({link}) | {ids or '—'} | {name} |")
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("testdisk", type=Path, help="upstream checkout at the revision in NOTICE")
    binary = "rescue.exe" if sys.platform == "win32" else "rescue"
    parser.add_argument("--rescue", type=Path, default=ROOT / "target" / "debug" / binary,
                        help="CLI path (default target/debug/rescue)")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="fail if either inventory is stale")
    mode.add_argument("--json", action="store_true", help="print registration details instead")
    args = parser.parse_args()
    try:
        rows = registrations(args.testdisk)
        callbacks.extract(args.testdisk, rows)
        full, variants = audit(args.rescue, rows)
        if args.json:
            print(json.dumps(rows, indent=2))
            return
        notice = (ROOT / "NOTICE").read_text(encoding="utf8")
        revision = re.search(r"Revision ([a-f0-9]{40})", notice)[1]
        pages = {
            DOC: render(full, variants, rows, revision),
            CHECKS: callbacks.render(full, rows, revision),
        }
        for page, result in pages.items():
            if args.check:
                require(page.read_text(encoding="utf8") == result,
                        f"docs/{page.name} is stale. Regenerate without --check")
            else:
                page.write_bytes(result.encode("utf8"))
        print(f"Format and callback inventories cover {len(rows)} registrations and {len(full)} keys")
    except (OSError, ValueError, IndexError, KeyError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"inventory: {error}\n")


if __name__ == "__main__":
    main()
