"""Recheck the ten previously missed shuffled ZIPs against pinned PhotoRec."""
import argparse
from collections import Counter
from contextlib import chdir
import io
import os
from pathlib import Path
import random
import tempfile
import zipfile

from compare import REPO, save, sha
from compare_fragments import SECTOR, candidate, check_mapping, outcome, reference
from compare_zip_members import Streaming, fixture

SEEDS = (0, 24, 27, 40, 41, 83, 85, 101, 109, 141)
UNSUPPORTED = {27, 40}


def shuffled(seed):
    """Replay the generator in compare_zip_members.stress, including RNG order."""
    rng = random.Random(seed)
    buf = Streaming() if seed % 2 else io.BytesIO()
    with zipfile.ZipFile(buf, "w") as archive:
        for index in range(rng.randint(2, 7)):
            info = zipfile.ZipInfo(f"name{index}.bin")
            payload = rng.randbytes(rng.randint(0, 1500))
            if index % 3 == 1:
                info.compress_type = zipfile.ZIP_DEFLATED
                payload *= 3
            archive.writestr(info, payload)
    original = buf.getvalue()
    slots = rng.sample(range(64), (len(original) + SECTOR - 1) // SECTOR)
    background = rng.randbytes(64 * SECTOR) if seed & 2 else bytes(64 * SECTOR)
    return original, slots, fixture(original, "random", slots, background)


def measure(seed, original, slots, disk, backend, binary, enabled):
    with tempfile.TemporaryDirectory() as work, chdir(work):
        src = Path("fixture.dd")
        src.write_bytes(disk)
        src.chmod(0o400)
        data, stats, hit = backend(binary, src, "zip", enabled)
        if src.read_bytes() != disk:
            raise ValueError(f"{binary} changed seed {seed}")
    result = outcome(original, data)
    if hit is not None and result == "exact":
        check_mapping(hit, slots, len(original))
    return result, data, stats


def additional(rescue):
    """Use another 1,000 seeds past the original sample, without PhotoRec."""
    totals = Counter()
    for seed in range(160, 1160):
        original, slots, disk = shuffled(seed)
        if len(original) <= 2 * SECTOR:
            continue
        result, _, stats = measure(seed, original, slots, disk, candidate, rescue, True)
        if result == "missing":
            print("missed", seed, slots, stats)
        elif result != "exact":
            raise ValueError(f"incorrect bytes for seed {seed}")
        totals[result] += 1
    print("Additional Rescue cases", dict(totals))


def compare(seed, photorec, rescue):
    original, slots, disk = shuffled(seed)
    row = dict(seed=seed, sectors=" ".join(map(str, slots)), image_sha256=sha(disk),
               original_bytes=len(original), original_sha256=sha(original))
    for name, backend, binary, enabled in (
        ("photorec", reference, photorec, False),
        ("photorec_bf", reference, photorec, True),
        ("rescue", candidate, rescue, False),
        ("rescue_fragments", candidate, rescue, True),
    ):
        row[name], data, stats = measure(seed, original, slots, disk, backend, binary, enabled)
        row[name + "_bytes"] = len(data) if data is not None else ""
        row[name + "_sha256"] = sha(data) if data is not None else ""
        row.update(stats)
    return row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="new CSV file")
    parser.add_argument("--additional", action="store_true", help="also run seeds 160 through 1159")
    parser.add_argument("--rescue", type=Path, default=REPO / "target/release/rescue")
    ref = os.environ.get("REFERENCE_BIN")
    parser.add_argument("--photorec", type=Path, default=Path(ref) / "photorec" if ref else None)
    args = parser.parse_args()
    if not args.photorec or args.output.exists():
        parser.error("supply a PhotoRec binary and an unused CSV path")
    photorec = args.photorec.resolve(strict=True)
    rescue = args.rescue.resolve(strict=True)
    with tempfile.TemporaryDirectory() as home:
        os.environ.update(HOME=home, TERM="xterm", LC_ALL="C", TZ="UTC")
        for binary in (photorec, rescue):
            print(binary.name, sha(binary.read_bytes()))
        rows = [compare(seed, photorec, rescue) for seed in SEEDS]
        if args.additional:
            additional(rescue)
    save(args.output, rows)
    for name in ("photorec", "photorec_bf", "rescue", "rescue_fragments"):
        print(name, dict(Counter(row[name] for row in rows)))
    for row in rows:
        expected = "missing" if row["seed"] in UNSUPPORTED else "exact"
        if row["rescue_fragments"] != expected or row["fragment_limited"] or row["fragment_ambiguous"]:
            raise SystemExit(f"unexpected fragment outcome {row}")


if __name__ == "__main__":
    main()
