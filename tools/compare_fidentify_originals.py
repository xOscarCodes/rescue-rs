"""Compare plain or checked fidentify labels on original files and their bounded prefixes."""
import argparse
from collections import Counter
from contextlib import chdir
import os
from pathlib import Path
import re
import shutil
import tempfile

from compare import REPO, classify, demo, generated, identify, run, save, sha
from compare_fidentify import labels


def checked(folder, *command):
    # Both CLIs print file_size for a measured end. Rust JSON's file_size
    # means the input length instead. C wraps the original length in FIXME.
    labels, sizes = {}, {}
    for line in run(*command, "--check", folder).splitlines():
        name, value = line.split(": ", 1)
        name = Path(name).name
        match = re.fullmatch(r"(\S+)(?: file_size=(\d+)(?: original=\d+| \(FIXME: original=\d+\))?)?", value)
        if name in labels or not match:
            raise ValueError(f"unexpected fidentify record: {line}")
        label, size = match.groups()
        labels[name] = "" if label == "unknown" else label
        sizes[name] = int(size) if size else None
    if set(labels) != {p.name for p in folder.iterdir()}:
        raise ValueError(f"missing fidentify records for {folder}")
    return labels, sizes


def size_result(c, rust):
    if c == rust:
        return "neither" if c is None else "same size"
    if c is None:
        return "Rescue only"
    return "fidentify only" if rust is None else "different size"


def compare(exe, originals, mode, limit, check):
    folder = Path(mode)
    folder.mkdir()
    inputs = {f"{i:02d}.{ext}": data[:limit] for i, (ext, data) in enumerate(originals)}
    for name, data in inputs.items():
        (folder / name).write_bytes(data)
    if check:
        reference, c_sizes = checked(folder, "fidentify")
        rust, rust_sizes = checked(folder, exe, "fidentify")
    else:
        reference = identify(folder)
        rust = labels(exe, folder)
    rows = []
    for name, data in inputs.items():
        if (folder / name).read_bytes() != data:
            raise ValueError(f"changed input {name}")
        result = classify(reference[name], rust[name])
        rows.append(dict(mode=mode, sample=name, size=len(data), sha256=sha(data),
                         upstream=reference[name], rescue=rust[name], result=result))
        if check:
            rows[-1].update(upstream_size=c_sizes[name], rescue_size=rust_sizes[name],
                            size_result=size_result(c_sizes[name], rust_sizes[name]))
        if rust[name] != reference[name]:
            print(mode, name, reference[name] or "unknown", rust[name] or "unknown")
    print(mode, len(rows), dict(Counter(row["result"] for row in rows)))
    if check:
        print(mode, "sizes", dict(Counter(row["size_result"] for row in rows)))
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rescue", type=Path, default=REPO / "target/release/rescue")
    parser.add_argument("--limit", type=int, default=1024, help="maximum prefix size in bytes")
    parser.add_argument("--check", action="store_true",
                        help="compare checked labels and report size differences separately")
    parser.add_argument("--output", type=Path, help="optional new CSV file")
    args = parser.parse_args()
    if args.limit <= 0:
        parser.error("limit must be positive")
    if args.output and args.output.exists():
        parser.error("output already exists")
    if "REFERENCE_BIN" in os.environ:
        os.environ["PATH"] = str(Path(os.environ["REFERENCE_BIN"]).resolve()) + os.pathsep + os.environ["PATH"]
    reference = shutil.which("fidentify")
    if not reference or not shutil.which("ffmpeg"):
        parser.error("requires the pinned fidentify and FFmpeg")
    exe = args.rescue.resolve(strict=True)
    for program in [Path(reference), exe]:
        print(program.name, sha(program.read_bytes()))
    with tempfile.TemporaryDirectory() as tmp, chdir(tmp):
        os.environ.update(HOME=tmp, TZ="UTC", LC_ALL="C")
        base = demo()[1]
        originals = [*base.values(), *generated(base)[1].values()]
        rows = compare(exe, originals, "whole", None, args.check)
        rows += compare(exe, originals, f"prefix-{args.limit}", args.limit, args.check)
    if args.output:
        save(args.output, rows)
    if any(row["upstream"] != row["rescue"] for row in rows):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
