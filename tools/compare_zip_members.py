"""Measure multi-member ZIP recovery on small synthetic images with known orders."""
import argparse
from collections import Counter
from contextlib import chdir
import hashlib
import io
import os
from pathlib import Path
import random
import tempfile
import zipfile

from compare import REPO, save, sha
from compare_fragments import SECTOR, candidate, check_mapping, outcome, reference

LAYOUTS = {
    "intact": (8, 9, 10, 11, 12, 13, 14),
    "two_gaps": (8, 10, 11, 13, 14, 15, 16),
    "three_gaps": (8, 10, 11, 13, 14, 16, 17),
    "split_directory": (8, 10, 11, 12, 13, 14, 17),
    "earlier_tail": (24, 5, 28, 9, 11, 12, 4),
    "shuffled": (56, 5, 27, 1, 18, 39, 44),
    "bad_payload": (8, 10, 11, 13, 14, 16, 17),
    "bad_directory": (24, 5, 28, 9, 11, 12, 4),
    "overwritten": (8, 9, 10, 11, 12, 13, 14),
}


class Streaming(io.BytesIO):
    """Force signed data descriptors in Python's ZIP writer."""

    def seek(self, *args):
        raise io.UnsupportedOperation("sequential output")


def archive(streaming):
    buf = Streaming() if streaming else io.BytesIO()
    members = {}
    with zipfile.ZipFile(buf, "w") as z:
        for name, length in (("alpha.bin", 930), ("bravo.bin", 911), ("charlie.bin", 921)):
            raw = hashlib.shake_256(name.encode("ascii")).digest(length)
            info = zipfile.ZipInfo(name)
            if name == "bravo.bin":
                raw *= 3
                info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, raw)
            members[name] = raw
    data = buf.getvalue()
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        if any(bool(i.flag_bits & 8) != streaming for i in z.infolist()):
            raise ValueError("unexpected descriptor mode")
        if {n: z.read(n) for n in z.namelist()} != members:
            raise ValueError("invalid fixture")
        if not (5 * SECTOR < z.start_dir < 6 * SECTOR < len(data) - 22 < len(data) <= 7 * SECTOR):
            raise ValueError("expected a directory across the last two sectors")
    return data


def fixture(original, layout, slots, background=None):
    data = bytearray(original)
    if layout == "bad_payload":
        data[670] ^= 1
    elif layout == "bad_directory":
        data[data.index(b"PK\x01\x02") + 16] ^= 1
    elif layout == "overwritten":
        data[3 * SECTOR:4 * SECTOR] = b"\xa5" * SECTOR
    disk = bytearray(background if background is not None else b"\xa5" * (64 * SECTOR))
    for i, slot in enumerate(slots):
        block = data[i * SECTOR:(i + 1) * SECTOR]
        start = slot * SECTOR
        disk[start:start + len(block)] = block
    return bytes(disk)


def compare(photorec, rescue, streaming, layout, slots):
    original = archive(streaming)
    disk = fixture(original, layout, slots)
    row = dict(writer="streaming" if streaming else "seekable", layout=layout,
               sectors=" ".join(map(str, slots)), image_sha256=sha(disk),
               original_bytes=len(original), original_sha256=sha(original))
    for name, backend, binary, enabled in (
        ("photorec", reference, photorec, False),
        ("photorec_bf", reference, photorec, True),
        ("rescue", candidate, rescue, False),
        ("rescue_fragments", candidate, rescue, True),
    ):
        with tempfile.TemporaryDirectory() as work, chdir(work):
            src = Path("fixture.dd")
            src.write_bytes(disk)
            src.chmod(0o400)
            data, stats, hit = backend(binary, src, "zip", enabled)
            if src.read_bytes() != disk:
                raise ValueError(f"{name} modified the image")
        row[name] = outcome(original, data)
        if hit is not None and row[name] == "exact":
            check_mapping(hit, slots, len(original))
        row[name + "_bytes"] = len(data) if data is not None else ""
        row[name + "_sha256"] = sha(data) if data is not None else ""
        row.update(stats)
    return row


def stress(rescue):
    """Run a separate randomized Rescue check without changing the comparison CSV."""
    totals = Counter()
    for seed in range(160):
        rng = random.Random(seed)
        buf = Streaming() if seed % 2 else io.BytesIO()
        with zipfile.ZipFile(buf, "w") as z:
            for index in range(rng.randint(2, 7)):
                info = zipfile.ZipInfo(f"name{index}.bin")
                payload = rng.randbytes(rng.randint(0, 1500))
                if index % 3 == 1:
                    info.compress_type = zipfile.ZIP_DEFLATED
                    payload *= 3
                z.writestr(info, payload)
        original = buf.getvalue()
        if len(original) <= 2 * SECTOR:
            continue
        slots = rng.sample(range(64), (len(original) + SECTOR - 1) // SECTOR)
        background = rng.randbytes(64 * SECTOR) if seed & 2 else bytes(64 * SECTOR)
        disk = fixture(original, "random", slots, background)
        with tempfile.TemporaryDirectory() as work, chdir(work):
            src = Path("fixture.dd")
            src.write_bytes(disk)
            src.chmod(0o400)
            data, stats, hit = candidate(rescue, src, "zip", True)
            if src.read_bytes() != disk:
                raise ValueError("changed source image")
        result = outcome(original, data)
        if result == "exact":
            check_mapping(hit, slots, len(original))
        elif result != "missing":
            raise ValueError(f"incorrect output for seed {seed}")
        else:
            print("missed", seed, slots, stats)
        totals[result] += 1
    print("Rescue stress test", dict(totals))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="new CSV file")
    parser.add_argument("--rescue", type=Path, default=REPO / "target/release/rescue")
    parser.add_argument("--stress", action="store_true", help="also test independent shuffled ZIPs with Rescue")
    ref = os.environ.get("REFERENCE_BIN")
    parser.add_argument("--photorec", type=Path, default=Path(ref) / "photorec" if ref else None)
    args = parser.parse_args()
    if not args.photorec or args.output.exists():
        parser.error("supply a PhotoRec binary and an unused CSV path")
    rescue = args.rescue.resolve(strict=True)
    photorec = args.photorec.resolve(strict=True)
    with tempfile.TemporaryDirectory() as home:
        os.environ.update(HOME=home, TERM="xterm", LC_ALL="C", TZ="UTC")
        for binary in (photorec, rescue):
            print(binary.name, sha(binary.read_bytes()))
        rows = [compare(photorec, rescue, streaming, name, slots)
                for streaming in (False, True) for name, slots in LAYOUTS.items()]
        if args.stress:
            stress(rescue)
    save(args.output, rows)
    for name in ("photorec", "photorec_bf", "rescue", "rescue_fragments"):
        print(name, dict(Counter(row[name] for row in rows)))
    for row in rows:
        expected = "missing" if row["layout"] in ("bad_payload", "bad_directory", "overwritten") else "exact"
        if row["rescue_fragments"] != expected:
            raise SystemExit(f"unexpected fragment outcome {row}")


if __name__ == "__main__":
    main()
