"""Compare selected and unrestricted fidentify labels on all registered headers."""
import argparse
from collections import Counter, defaultdict
from contextlib import chdir
import json
import os
from pathlib import Path
import shutil
import tempfile

from compare import REPO, classify, identify, run, save, sha


def labels(exe, directory, *flags):
    hits = {}
    for line in run(exe, "--json", "fidentify", *flags, directory).splitlines():
        row = json.loads(line)
        name = row["path"]
        if name in hits or row["input"] != 0:
            raise ValueError("extra label")
        hit = row["identification"]
        hits[name] = hit["extension"] if hit else ""
    if set(hits) != {p.name for p in directory.iterdir()}:
        raise ValueError(f"missing fidentify records for {directory}")
    return hits


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="new CSV file")
    parser.add_argument("--rescue", type=Path, default=REPO / "target/release/rescue")
    parser.add_argument("--unchecked", action="store_true", help="compare plain fidentify without --check")
    args = parser.parse_args()
    flags = [] if args.unchecked else ["--check"]
    rust_flags = [] if args.unchecked else ["/check"]
    output = args.output.resolve()
    if output.exists():
        parser.error("output file already exists")
    if "REFERENCE_BIN" in os.environ:
        os.environ["PATH"] = str(Path(os.environ["REFERENCE_BIN"]).resolve()) + os.pathsep + os.environ["PATH"]
    reference = shutil.which("fidentify")
    if not reference:
        parser.error("put the pinned fidentify on PATH or set REFERENCE_BIN")
    exe = args.rescue.resolve(strict=True)
    rules = json.loads((REPO / "src/signatures.json").read_bytes())
    for path in [Path(reference), exe]:
        print(path.name, sha(path.read_bytes()))
    with tempfile.TemporaryDirectory() as work, chdir(work):
        os.environ.update(HOME=work, TZ="UTC", LC_ALL="C")
        probes = Path("probes")
        probes.mkdir()
        groups = defaultdict(list)
        digests = {}
        for i, rule in enumerate(rules):
            probe = bytes(rule["offset"]) + bytes.fromhex(rule["hex"])
            if len(probe) > 65536:
                raise ValueError("probe exceeds 64 KiB")
            data = probe.ljust(65536, b"\0")
            (probes / str(i)).write_bytes(data)
            digests[str(i)] = sha(data)
            groups[rule["hint"]].append(str(i))

        c = identify(probes, *flags)
        rust = labels(exe, probes, *rust_flags)
        selected = {}
        selected_rust = {}
        for seq, (hint, names) in enumerate(groups.items()):
            directory = Path(f"family-{seq}")
            directory.mkdir()
            for name in names:
                (probes / name).rename(directory / name)
            selected.update(identify(directory, "+" + hint, *flags))
            selected_rust.update(labels(exe, directory, *rust_flags, "+" + hint))
            if any(sha((directory / name).read_bytes()) != digests[name] for name in names):
                raise ValueError("changed input")
        rows = []
        for i, rule in enumerate(rules):
            name = str(i)
            rows.append(dict(index=i, hint=rule["hint"], key=rule["key"],
                             upstream=c[name], rescue=rust[name], result=classify(c[name], rust[name]),
                             selected_upstream=selected[name], selected_rescue=selected_rust[name],
                             selected_result=classify(selected[name], selected_rust[name])))
        save(output, rows)
        for col in ["result", "selected_result"]:
            print(col, dict(Counter(row[col] for row in rows)))


if __name__ == "__main__":
    main()
