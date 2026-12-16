#!/usr/bin/env python3
"""Compare the embedded bootstrap with the pinned TestDisk C array as data."""
import argparse
import ast
from hashlib import sha256
from pathlib import Path
import re


SOURCE = "8316472a050c988e9d0ba6d4746b107c9962244cb6e0e0789b992c554c3aca71"
BOOTSTRAP = "a258bfc518f4ca8a76914a1194d45d8ec22a98baf22cd903281705e97bdb964c"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("upstream", type=Path, help="TestDisk checkout pinned in NOTICE")
    args = parser.parse_args()
    source = (args.upstream / "src" / "parti386.c").read_bytes().replace(b"\r\n", b"\n")
    if sha256(source).hexdigest() != SOURCE:
        raise SystemExit("Unexpected parti386.c revision. Check the commit in NOTICE.")
    begin = "const unsigned char mbr_code_testdisk[DEFAULT_SECTOR_SIZE]={"
    body = source.decode().split(begin, 1)[1].split("};", 1)[0]
    items = ast.literal_eval("[" + body + "]")
    sector = bytes(ord(x) if isinstance(x, str) else x for x in items)
    file = Path(__file__).resolve().parents[1] / "src" / "disk" / "testdisk_boot.rs"
    array = file.read_text(encoding="utf-8").split("= [", 1)[1].split("];", 1)[0]
    embedded = bytes(int(x, 16) for x in re.findall(r"0x[0-9a-fA-F]{2}", array))
    if len(sector) != 512 or embedded != sector[:0x1B8] or sha256(embedded).hexdigest() != BOOTSTRAP:
        raise SystemExit("Embedded bootstrap differs from pinned TestDisk.")
    print(f"Verified all {len(embedded)} bytes. SHA-256 {BOOTSTRAP}")


if __name__ == "__main__":
    main()
