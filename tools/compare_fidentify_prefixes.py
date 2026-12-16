"""Compare bounded prefixes and intact controls in both fidentify modes, with and without selectors."""
import argparse
from collections import Counter, defaultdict
from contextlib import chdir
import json
import os
from pathlib import Path
import shutil
import tempfile

from compare import REPO, classify, demo, generated, identify, save, sha
from compare_fidentify import labels
from compare_fidentify_originals import checked, size_result


# The source registration can differ from the extension of an original.
HINTS = {
    "aiff": "aif", "avi": "riff", "eml": "txt", "html": "tx?", "ics": "tx?",
    "jar": "zip", "jp2": "mov", "m4a": "mov", "mp4": "mov", "opus": "ogg",
    "pbm": "pnm", "pgm": "pnm", "ppm": "pnm", "rtf": "tx?", "svg": "tx?",
    "tiff": "tif", "wav": "riff", "webm": "mkv", "webp": "riff", "wma": "asf",
    "xml": "tx?",
}
LIMITS = [1, 2, 3, 4, 5, 8, 12, 15, 16, 17, 20, 25, 27, 32, 44, 48, 64, 80, 96,
          112, 128, 176, 192, 256, 288, 320, 384, 448, 512, 768, 1024, 2048, 4096,
          8192, 16384, 32768, 65536]


def compare(exe, folder, inputs, hint=""):
    flags = ["+" + hint] if hint else []
    rows = []
    for mode in ("plain", "checked"):
        if mode == "checked":
            c, c_sizes = checked(folder, "fidentify", *flags)
            # A short final read in file_rsearch can make a footer appear to
            # extend beyond EOF after a longer file. Recheck impossible ends
            # with a fresh reference process and only that input.
            for name, end in c_sizes.items():
                if end is not None and end > inputs[name][1]:
                    with tempfile.TemporaryDirectory() as single:
                        path = Path(single) / name
                        shutil.copyfile(folder / name, path)
                        one, sizes = checked(Path(single), "fidentify", *flags)
                        c[name], c_sizes[name] = one[name], sizes[name]
            rust, rust_sizes = checked(folder, exe, "fidentify", *flags)
        else:
            c, rust = identify(folder, *flags), labels(exe, folder, *flags)
            c_sizes, rust_sizes = {}, {}
        for name, (sample, size, whole, digest) in inputs.items():
            if sha((folder / name).read_bytes()) != digest:
                raise ValueError(f"changed input {name}")
            a, b = c_sizes.get(name), rust_sizes.get(name)
            rows.append(dict(sample=sample, size=size, whole=whole, sha256=digest,
                             hint=hint, mode=mode, upstream=c[name], rescue=rust[name],
                             result=classify(c[name], rust[name]), upstream_size=a,
                             rescue_size=b, size_result=size_result(a, b) if mode == "checked" else ""))
    return rows


def matrix(exe, limits):
    base = demo()[1]
    originals = [*base.values(), *generated(base)[1].values()]
    hints = {r["hint"] for r in json.loads((REPO / "src/signatures.json").read_bytes())}
    folder = Path("probes")
    folder.mkdir()
    groups = defaultdict(dict)
    inputs = {}
    for index, (ext, data) in enumerate(originals):
        hint = HINTS.get(ext, ext)
        if ext not in ("aac", "tga") and hint not in hints:
            raise ValueError(f"unknown selector for {ext}")
        # Always include the whole file once. Don't count it again at larger limits.
        for n in sorted({min(len(data), limit) for limit in limits} | {len(data)}):
            name = f"{index:02d}-{n}.{ext}"
            (folder / name).write_bytes(data[:n])
            inputs[name] = (ext, n, int(n == len(data)), sha(data[:n]))
            if hint in hints:
                groups[hint][name] = inputs[name]
    rows = compare(exe, folder, inputs)
    for i, (hint, subset) in enumerate(groups.items()):
        selected = Path(f"group-{i}")
        selected.mkdir()
        for name in subset:
            (folder / name).rename(selected / name)
        rows.extend(compare(exe, selected, subset, hint))
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rescue", type=Path, default=REPO / "target/release/rescue")
    parser.add_argument("--limits", type=int, nargs="+", default=LIMITS,
                        help="up to 512 prefix lengths between 1 and 65536 bytes")
    parser.add_argument("--output", type=Path, help="new CSV of labels, sizes and SHA-256 digests")
    args = parser.parse_args()
    if len(args.limits) > 512 or not all(1 <= n <= 65536 for n in args.limits):
        parser.error("expected up to 512 limits from 1 to 65536")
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
        rows = matrix(exe, args.limits)
    if args.output:
        save(args.output, rows)
    for selected in (False, True):
        for mode in ("plain", "checked"):
            group = [r for r in rows if bool(r["hint"]) == selected and r["mode"] == mode]
            print("selected" if selected else "all", mode, len(group),
                  dict(Counter(r["result"] for r in group)))
            if mode == "checked":
                print("sizes", dict(Counter(r["size_result"] for r in group)))
    differences = [r for r in rows if r["upstream"] != r["rescue"]]
    for r in differences[:20]:
        print(r["mode"], r["hint"] or "all", r["sample"], r["size"],
              r["upstream"] or "unknown", r["rescue"] or "unknown")
    if differences:
        raise SystemExit(f"{len(differences)} label disagreements")


if __name__ == "__main__":
    main()
