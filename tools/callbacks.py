"""Read PhotoRec's header callback bodies for tools/inventory.py.

This is a small extractor for the revision in NOTICE, not a general C parser.
Scope every assignment to the header that can reach it. For example the
shared file_txt.c has different checks for XML, generic text and SNZ.
"""

from collections import Counter, defaultdict
import hashlib
import re


# Hash the files we parse, including the two TIFF implementations registered
# from file_tiff.c. A new revision requires a review of the extraction rules.
SOURCE_SHA256 = "01ea9726a5a7faa0b99a9004533f4f00a87a2cae49c5df909e75c3dd5e4eb057"
TIFF = {"tiff_be": "file_tiff_be.c", "tiff_le": "file_tiff_le.c"}

# Remove contracts, comments and literals, retaining source line numbers.
IGNORE = re.compile(r"""//[^\n]*|/\*.*?\*/|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'""", re.S)
# These header functions all end in a column-zero closing brace.
FUNCTION = re.compile(
    r"^(?:static\s+)?(?:void|int|unsigned int)\s+(header_\w+)\s*\([^(){};]*\)\s*\{(.*?)^\}",
    re.M | re.S,
)
CALL = re.compile(r"\b(header_\w+)\s*\(")
ASSIGN = re.compile(
    r"file_recovery_new->(data_check|file_check|calculated_file_size|min_filesize)"
    r"\s*=(?!=)\s*([^;]*);"
)


def extract(checkout, rows):
    """Attach the direct and delegated assignments to every registration."""
    digest = hashlib.sha256()
    functions = {}
    for name in sorted({r["source"] for r in rows} | set(TIFF.values())):
        raw = (checkout / "src" / name).read_bytes().replace(b"\r\n", b"\n")
        digest.update(name.encode("ascii") + b"\0" + raw + b"\0")
        code = IGNORE.sub(lambda m: " " + "\n" * m[0].count("\n"), raw.decode("latin1"))
        remaining = Counter(ASSIGN.findall(code))
        for match in FUNCTION.finditer(code):
            key = name, match[1]
            if key in functions:
                raise ValueError(f"ambiguous function {key}")
            functions[key] = code.count("\n", 0, match.start()) + 1, match[2]
            remaining.subtract(ASSIGN.findall(match[2]))
        if any(remaining.values()):
            raise ValueError(f"unaccounted header assignments in {name}")
    if digest.hexdigest() != SOURCE_SHA256:
        raise ValueError("C sources differ from the reference revision in NOTICE")

    reached = set()
    for row in rows:
        cb = row["callback"]
        name = TIFF[cb] if row["source"] == "file_tiff.c" else row["source"]
        header = cb if cb == "header_save_xfs" else "header_check_" + cb
        seen, pending = set(), {header}
        values = defaultdict(set)
        while pending:
            fn = pending.pop()
            seen.add(fn)
            reached.add((name, fn))
            _, body = functions[name, fn]
            # header_ignored* belongs to the scanner and does not set the
            # candidate's size fields. All other header_* calls are local.
            calls = set(CALL.findall(body)) - {"header_ignored", "header_ignored_adv"}
            pending.update(calls - seen)
            for field, value in ASSIGN.findall(body):
                if field in {"data_check", "file_check"}:
                    value = value.strip().lstrip("&")
                    if value == "NULL":
                        continue
                    if not re.fullmatch(r"\w+", value):
                        raise ValueError(f"review {name} {fn} assignment {field}={value}")
                values[field].add(value)
        info = {
            "source": name, "line": functions[name, header][0], "header": header,
            "helpers": sorted(seen - {header}),
            "min_filesize": bool(values["min_filesize"]),
            "calculated_file_size": bool(values["calculated_file_size"]),
            "data_check": sorted(values["data_check"]),
            "file_check": sorted(values["file_check"]),
        }
        if info["data_check"] or info["file_check"]:
            info["evidence"] = "Callback"
        elif info["calculated_file_size"]:
            raise ValueError(f"review {name} {header} with unconsumed size")
        else:
            info["evidence"] = "Minimum" if info["min_filesize"] else "Header"
        row["upstream"] = info

    # This optional UTF-16 registration is disabled in the reference build.
    unused = {k for k, (_, body) in functions.items() if ASSIGN.search(body)} - reached
    if unused != {("file_txt.c", "header_check_le16_txt")}:
        raise ValueError(f"review C size assignments in unregistered headers {sorted(unused)}")


# Review the fallback paths whenever a Rust reader's integrity levels change.
# Only keys with C data_check or file_check assignments need an explanation.
ESTIMATES = {
    "bfa": "C checks a minimum. Rust adds the header to the declared payload as a lower bound. Padding can follow.",
    "dovecot": "C checks the beginning of the data stream. Rust tests the 80 KiB zero run and following bytes. Neither test locates the end.",
    "fh5": "C allows up to 4 KiB beyond the declared data. Rust checks an AGD1 dictionary and record references, retaining the capped estimate for unsupported layouts.",
    "fp7": "Both round the available length down to a 4 KiB page boundary.",
    "rw2": "C checks TIFF references but deliberately avoids truncating RW2. Rust measures selected simple Panasonic RAW 1 layouts. Private data can follow other layouts.",
    "snz": "Both scan a text run. A non-text byte is a heuristic stopping point.",
    "win": "Both scan Opera preferences as text. Rust stops at invalid UTF-8 or a disallowed control byte.",
    "dat": "The IE callback sets a size. Account and history headers supply only minimums.",
    "drw": "The Pro/ENGINEER reader checks a footer. The Designer reader has no C end check.",
    "ecryptfs": "C allows up to 1 MiB beyond the plaintext length. Rust also measures encrypted extents when geometry is available.",
    "exe": "PE sections supply a size. The NE and DOS with i386 COFF branches have no C end check. Rust also measures conventional NE layouts.",
    "fasttxt": "C mixes text runs, specialized footers and header-only UTF-16 XML. Rust checks selected terminated formats including ASCII STL and estimates plain runs.",
    "gpg": "Both walk packet lengths. Old indeterminate encrypted packets can leave the end unknown.",
    "mb": "Maya has a declared length. The MPLE registration has no C end check.",
    "orf": "IIRO uses TIFF directories. The IIRS registration has no C end check. Rust measures simple uncompressed IIRS strips.",
    "pct": "C rounds down using the wrapped length. Rust prefers a matching EndPic opcode and uses a rounded estimate otherwise.",
    "pst": "PST and DBX have length checks. The Windows Address Book registration has no C end check.",
    "qbb": "QBB and the MAUI variant of QBW have length checks. The Sybase QBW registration has no C end check.",
    "r3d": "RED1 has an atom walk. The RED2 registration has no C end check. Rust checks for a conventional atom index and trailer.",
    "tib": "C checks v2 sectors only. Rust estimates v1 and v2 without the trailer, trimming trailing zero sectors for v2.",
    "txt": "Both use text runs and selected format cues. Rust measures terminated HTML, vCard and EMLX where recognized.",
    "xfs": "The superblock supplies a block size. C stops immediately for other metadata. Rust measures corroborated AGF sectors and otherwise estimates 512 bytes.",
}


def render(full, rows, revision):
    by_key = defaultdict(dict)
    for r in rows:
        if r["recover"]:
            c = r["upstream"]
            by_key[r["key"]][c["source"], c["header"]] = c

    totals = Counter()
    review = []
    for key, info in sorted(full.items()):
        readers = by_key[key].values()
        count = sum(c["evidence"] == "Callback" for c in readers)
        if not readers:
            kind = "Separate Rust selector"
        elif count == 0:
            kind = "No header assigns a check"
        elif count == len(readers):
            kind = "Every header assigns a check"
        else:
            kind = "Some headers assign a check"
        totals[kind, info["end"]] += 1
        if count and info["end"] != "Boundary":
            if key not in ESTIMATES:
                raise ValueError(f"explain {key} estimates in tools/callbacks.py")
            review.append(f"| `{key}` | {info['end']} | {ESTIMATES[key]} |")

    none = "No header assigns a check"
    n = sum(info["end"] == "Estimate" for info in full.values())
    no_check = totals[none, "Estimate"]
    lines = [f"""# PhotoRec end checks by format

Of {n} [estimate-only keys](formats.md#how-rescue-finds-the-end), {no_check} have no
registered PhotoRec header that assigns a data or final file check. The other
{n - no_check} have checks that still leave the original length uncertain. A **Mixed**
key can yield a boundary for one variant and an estimate for another.

| PhotoRec header functions for a key | Rust Boundary | Rust Mixed | Rust Estimate | Keys |
| --- | ---: | ---: | ---: | ---: |"""]
    for kind in [none, "Some headers assign a check", "Every header assigns a check",
                 "Separate Rust selector"]:
        counts = [totals[kind, end] for end in ["Boundary", "Mixed", "Estimate"]]
        lines.append(f"| {kind} | {counts[0]} | {counts[1]} | {counts[2]} | {sum(counts)} |")
    lines.append("""
Counts use the extended catalog. A C header can assign checks conditionally.
The table counts a function once if **any** branch assigns a check. It does
not imply that the check runs for every file, determines an exact length or
has identical Rust behavior.

## Why estimates remain when C assigns a check

| Key | Rust end | Evidence and limits |
| --- | --- | --- |""")
    lines.extend(review)
    lines.append(f"""
## Header functions

Each row links to the function definition in [TestDisk at the reference revision](https://github.com/cgsecurity/testdisk/tree/{revision}/src).
The {sum(map(len, by_key.values()))} key and function pairs below cover {sum(r["recover"] for r in rows)}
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
| --- | --- | --- | --- | --- | --- | --- |""")

    def names(c, field):
        return ", ".join(f"`{v.removeprefix(field + '_')}`" for v in c[field]) or "—"

    for key, readers in sorted(by_key.items()):
        for (_, fn), c in sorted(readers.items()):
            url = f"https://github.com/cgsecurity/testdisk/blob/{revision}/src/{c['source']}#L{c['line']}"
            fields = ", ".join(name for name, flag in [
                ("min", c["min_filesize"]), ("size", c["calculated_file_size"])
            ] if flag)
            lines.append(f"| `{key}` | {full[key]['end']} | [`{fn.removeprefix('header_check_')}`]({url}) "
                         f"| {c['evidence']} | {fields or '—'} | {names(c, 'data_check')} "
                         f"| {names(c, 'file_check')} |")
    return "\n".join(lines) + "\n"
