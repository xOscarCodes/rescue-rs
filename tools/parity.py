#!/usr/bin/env python3
"""Check the workflow ledger in docs/parity.md against the sources in NOTICE.

Requires Python 3.9+. Does not build or execute upstream code. The tables above
the marker are reviewed by hand. Only the source appendix is generated.
"""

import argparse
import hashlib
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
DOC = ROOT / "docs" / "parity.md"
MARKER = "<!-- tools/parity.py -->"
REVISION = "1656893508ab347212b9694e3fef40e6c26c3be4"
DIGEST = "24438d0296ebc15d1fb39fbcac8957d78eaab2952e4c2a13df0d4c73823e712d"
BASE = f"https://github.com/cgsecurity/testdisk/blob/{REVISION}/src/"
# Keep quoted strings intact while stripping comments and ACSL contracts.
TOKENS = re.compile(r"""//[^\n]*|/\*.*?\*/|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'""", re.S)


def upstream(checkout):
    notice = (ROOT / "NOTICE").read_text(encoding="utf8").splitlines()
    if f"Revision {REVISION}" not in notice:
        raise ValueError("review the source pin and extraction rules against NOTICE")
    payload = {}
    digest = hashlib.sha256()
    for path in sorted((checkout / "src").iterdir(), key=lambda p: p.name):
        if path.name != "Makefile.am" and path.suffix not in (".c", ".cpp"):
            continue
        raw = path.read_bytes().replace(b"\r\n", b"\n")
        digest.update(path.name.encode("utf8") + b"\0" + raw + b"\0")
        payload[path.name] = raw
    if digest.hexdigest() != DIGEST:
        raise ValueError(f"expected src/Makefile.am, src/*.c and src/*.cpp at {REVISION}")

    def strip_comment(match):
        token = match[0]
        return token if token[0] != "/" else " " + "\n" * token.count("\n")

    return {name: TOKENS.sub(strip_comment, raw.decode("latin1")) for name, raw in payload.items()}


def variants(source, name):
    """Read top-level, rustfmt-formatted enum variants used by this crate."""
    text = (ROOT / "src" / source).read_text(encoding="utf8")
    block = re.search(rf"^(?:pub )?enum {name} \{{(.*?)^\}}", text, re.M | re.S)
    if not block or re.search(r"^    #\[command\([^\]]*\bname\s*=", block[1], re.M):
        raise ValueError(f"review {name} extraction in src/{source}")
    items = re.findall(r"^    ([A-Z]\w*)[ ,(]", block[1], re.M)
    if not items or len(items) != len(set(items)):
        raise ValueError(f"cannot extract {name} variants from src/{source}")
    return items


def check_ledger(prose):
    commands = {re.sub(r"(?<!^)([A-Z])", r"-\1", item).lower()
                for item in variants("main.rs", "Command")}
    # The second column contains bare Rescue commands. Keep flags in column three.
    mentioned = set()
    for line in prose.splitlines():
        if line.startswith("| "):
            if line.count("|") != 4:
                raise ValueError(f"expected three columns in {line!r}")
            mentioned.update(re.findall(r"`([a-z][a-z0-9-]*)`", line.split("|")[2]))
    if commands != mentioned:
        raise ValueError(f"review CLI mapping in docs/parity.md. Missing {sorted(commands - mentioned)}, "
                         f"unknown {sorted(mentioned - commands)}")
    for target in re.findall(r"\]\(([^#):]+?)(?:#[^)]*)?\)", prose):
        if not (DOC.parent / target).is_file():
            raise ValueError(f"missing local evidence in docs/parity.md: {target}")


def labels(names):
    return ", ".join(f"`{name}`" for name in sorted(set(names), key=lambda n: (n.lower(), n)))


def appendix(files, prose):
    def calls(pattern, *sources):
        return labels(token for name in sources for token in re.findall(pattern, files[name]))

    lines = [
        MARKER, "",
        "## Source inventory", "",
        f"Extracted from the [upstream tree]({BASE.replace('/blob/', '/tree/')}) "
        f"at `{REVISION}`. Conditional branches are included even when a build disables them.",
        "",
        "| Dispatch | Identifiers in source |",
        "| --- | --- |",
        "| Partition choices in [chgarch.c] | " +
        calls(r"&arch_(\w+),", "chgarch.c") + " |",
        "| Search calls in [analyse.c], [godmode.c] and [partnone.c] without the `recover_` prefix | " +
        calls(r"\brecover_(\w+)\s*\(", "analyse.c", "godmode.c", "partnone.c") + " |",
        "| Directory readers in [dirpart.c] | " +
        calls(r"\bdir_partition_(\w+)_init\s*\(", "dirpart.c") + " |",
        "| Free-space filters in [photorec.c] | " +
        calls(r"\b(\w+)_remove_used_space\s*\(", "photorec.c") + " |",
        "| Rescue [filesystem enum](../src/filesystem.rs) | " +
        labels(variants("filesystem.rs", "Filesystem")) + " |",
        "",
        "The next rows identify PhotoRec modules worth comparing for metadata handling. "
        "They count files with a direct assignment to `file_recovery` or `file_recovery_new`, "
        "excluding literal zero and NULL. A module can include disabled code, several formats "
        "or hints excluded from carving.",
        "",
    ]
    for field in ("file_rename", "time"):
        assignment = re.compile(rf"\bfile_recovery(?:_new)?->{field}\s*=(?!=)(?!\s*(?:NULL|0)\s*;)")
        modules = [name[5:-2] for name, code in files.items()
                   if name.startswith("file_") and name.endswith(".c") and assignment.search(code)]
        lines.append(f"- `{field}` appears in {len(modules)} modules under `file_*.c`, "
                     f"including {labels(modules)}.")
    lines += [
        "", "### Command parsers", "",
        "The three entry points compare these options directly with `argv[i]`. "
        "The table keeps the slash forms and any distinct dash-only names.",
        "",
        "| Program | Direct option comparisons |",
        "| --- | --- |",
    ]
    for name in ("testdisk.c", "phmain.c", "fidentify.c"):
        flags = set(re.findall(r'\bstrcmp\(argv\[i\],\s*"([/-][^"]+)"', files[name]))
        unique = {f for f in flags if f.startswith("/") or "/" + f.lstrip("-") not in flags}
        lines.append(f"| [{name}] | {labels(unique)} |")
    lines += [
        "",
        "These are literal arguments to `check_command` grouped by source file. "
        "Trailing comma separators and repetitions are removed. The links go to the first "
        "such call. This index omits numeric parameters, dynamically matched names "
        "and interactive keys. It does not describe valid command sequences.",
        "",
        "| Parser | Literal tokens |",
        "| --- | --- |",
    ]
    literal = re.compile(r'\bcheck_command\s*\([^,\n]+,\s*"([^"]+)"')
    for name, code in files.items():
        first = literal.search(code)
        if first:
            start = code.count("\n", 0, first.start()) + 1
            tokens = labels(word.rstrip(",") for word in literal.findall(code))
            lines.append(f"| [{name}]({BASE}{name}#L{start}) | {tokens} |")
    lines.append("")
    refs = set(re.findall(r"\[(\w+\.c(?:pp)?|Makefile\.am)\](?!\()", prose + "\n".join(lines)))
    for name in sorted(refs):
        if name not in files:
            raise ValueError(f"unknown upstream source {name}")
        lines.append(f"[{name}]: {BASE}{name}")
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("testdisk", type=Path, help="upstream checkout or source archive root")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="fail on stale evidence (default)")
    mode.add_argument("--write", action="store_true", help="regenerate the source appendix")
    args = parser.parse_args()
    try:
        files = upstream(args.testdisk)
        current = DOC.read_text(encoding="utf8")
        if current.count(MARKER) != 1:
            raise ValueError(f"expected a single {MARKER} in docs/parity.md")
        prose = current.split(MARKER)[0]
        check_ledger(prose)
        updated = prose + appendix(files, prose)
        if args.write:
            DOC.write_bytes(updated.encode("utf8"))
        elif current != updated:
            raise ValueError("stale docs/parity.md appendix. Review changes and rerun with --write")
        print(f"Checked docs/parity.md against {len(files)} upstream sources and Rust commands")
    except (OSError, ValueError) as error:
        parser.exit(1, f"parity: {error}\n")


if __name__ == "__main__":
    main()
