"""Compare PhotoRec and Rescue fragment searches with known four-sector originals."""
import argparse
from collections import Counter
from contextlib import chdir
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import struct
import tempfile
import zipfile
import zlib

from compare import REPO, demo, findings, run, save, sha

SECTOR = 512
# Physical sectors in logical copy order. None means that sector was lost.
LAYOUTS = {
    "intact": (8, 9, 10, 11),
    "gap_ff": (8, 9, 11, 12),
    "gap_a5": (8, 9, 11, 12),
    "two_gaps": (8, 9, 11, 13),
    "earlier_tail": (8, 9, 5, 6),
    "swapped": (8, 9, 11, 10),
    "overwritten": (8, 9, None, 11),
}


def ogg_page(sequence, flags, payload):
    # One complete packet per page. Ogg uses an unreflected CRC with seed zero.
    count, remainder = divmod(len(payload), 255)
    page = (struct.pack("<4sBBQIIIB", b"OggS", 0, flags, 0, 9, sequence, 0, count + 1)
            + b"\xff" * count + bytes([remainder]) + payload)
    crc = 0
    for byte in page:
        crc ^= byte << 24
        for _ in range(8):
            crc = ((crc << 1) & 0xffffffff) ^ (0x04c11db7 if crc >> 31 else 0)
    return page[:22] + struct.pack("<I", crc) + page[26:]


def originals():
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    # Fixed payload, archive metadata and timestamps keep the comparison repeatable.
    data = hashlib.shake_256(b"rescue fragment comparison").digest(1800)
    header = struct.pack(">IIBBBBB", len(data), 1, 8, 0, 0, 0, 0)
    png = (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
           + chunk(b"IDAT", zlib.compress(b"\0" + data, 0)) + chunk(b"IEND", b""))
    ogg = ogg_page(0, 2, data[:50]) + ogg_page(1, 4, data[50:])
    archive = io.BytesIO()
    with zipfile.ZipFile(archive, "w") as out:
        out.writestr(zipfile.ZipInfo("sample.bin"), data)
    member = io.BytesIO()
    with gzip.GzipFile(fileobj=member, mode="wb", compresslevel=0, mtime=0) as out:
        out.write(data)
    jpg = dict(demo()[1].values())["jpg"]
    return {"jpg": jpg, "png": png, "ogg": ogg, "gz": member.getvalue(), "zip": archive.getvalue()}


def fixture(layout, original):
    if not 3 * SECTOR < len(original) <= 4 * SECTOR:
        raise ValueError("expected a four-sector original")
    image = bytearray(64 * SECTOR)
    if layout in ("gap_ff", "gap_a5", "two_gaps", "overwritten"):
        image[10 * SECTOR:11 * SECTOR] = (b"\xff" if layout == "gap_ff" else b"\xa5") * SECTOR
    if layout == "two_gaps":
        image[12 * SECTOR:13 * SECTOR] = b"\xa5" * SECTOR
    for i, sector in enumerate(LAYOUTS[layout]):
        if sector is not None:
            part = original[i * SECTOR:(i + 1) * SECTOR]
            start = sector * SECTOR
            image[start:start + len(part)] = part
    return bytes(image)


def reference(binary, src, family, brute):
    mode = "paranoid_bf" if brute else "paranoid"
    command = (f"partition_none,options,{mode},fileopt,everything,disable,{family},enable,"
               f"blocksize,{SECTOR},wholespace,search")
    run(binary, "/log", "/d", "c", "/cmd", src, command)
    log = Path("photorec.log").read_text()
    passes = [line for line in log.splitlines() if line.startswith("Pass ") and "STATUS_" in line]
    expected = f"(blocksize={SECTOR}) STATUS_EXT2_OFF" + ("_BF" if brute else "")
    if not passes or not passes[-1].endswith(expected) or "PhotoRec exited normally." not in log:
        raise ValueError("unexpected PhotoRec pass or incomplete run")
    # A brute-force success can appear twice in DFXML. Count physical files once.
    folder = Path("c.1")
    files = set(folder.iterdir())
    files.remove(folder / "report.xml")
    if Path("c.2").exists() or len(files) > 1:
        raise ValueError(f"unexpected extra PhotoRec outputs {files}")
    return (files.pop().read_bytes() if files else None), {}


def candidate(binary, src, family, fragments):
    folder = Path("rust")
    args = ["--fragments", "--fragment-block-size", str(SECTOR)] if fragments else []
    hits = findings(binary, "recover", src, "-o", folder, "--threads", "1",
                    "--formats", family, "--alignment", str(SECTOR), *args)
    report = json.loads(run(binary, "--quiet", "--json", "verify", folder))
    if not report["completed"] or report["checked"] != len(hits) or report["failed"] or report["extra"]:
        raise ValueError(f"Rescue verification failed {report}")
    summary = json.loads((folder / "summary.json").read_bytes())
    if summary["cancelled"] or summary["fragment_block_size"] != (SECTOR if fragments else 0):
        raise ValueError("unexpected Rescue configuration or incomplete run")
    stats = {k: summary[k] for k in ("fragment_limited", "fragment_ambiguous")} if fragments else {}
    if not hits:
        return None, stats
    (hit,) = hits
    data = (folder / hit["filename"]).read_bytes()
    if hit["size"] != len(data) or hit["sha256"] != sha(data):
        raise ValueError("Rescue output differs from event")
    image = src.read_bytes()
    runs = hit.get("fragments") or [hit]
    if data != b"".join(image[r["offset"]:r["offset"] + r["size"]] for r in runs):
        raise ValueError("Rescue output differs from physical runs")
    return data, stats


def outcome(original, data):
    if data is None:
        return "missing"
    if not data:
        raise ValueError("unexpected empty output")
    if data == original:
        return "exact"
    if data.startswith(original):
        return "trailing"
    if original.startswith(data):
        return "prefix"
    return "different"


def compare(photorec, rescue, family, original, layout):
    image = fixture(layout, original)
    row = dict(family=family, layout=layout, original_bytes=len(original), original_sha256=sha(original))
    for name, backend, binary, enabled in (
        ("photorec", reference, photorec, False),
        ("photorec_bf", reference, photorec, True),
        ("rescue", candidate, rescue, False),
        ("rescue_fragments", candidate, rescue, True),
    ):
        with tempfile.TemporaryDirectory() as tmp, chdir(tmp):
            src = Path("fixture.dd")
            src.write_bytes(image)
            src.chmod(0o400)
            data, stats = backend(binary, src, family, enabled)
            if src.read_bytes() != image:
                raise ValueError(f"{name} modified the source")
        row[name] = outcome(original, data)
        row[name + "_bytes"] = len(data) if data is not None else ""
        row[name + "_sha256"] = sha(data) if data is not None else ""
        row.update(stats)
    return row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="new CSV file")
    parser.add_argument("--rescue", type=Path, default=REPO / "target/release/rescue")
    reference_bin = os.environ.get("REFERENCE_BIN")
    parser.add_argument("--photorec", type=Path, help="trusted PhotoRec binary",
                        default=Path(reference_bin) / "photorec" if reference_bin else None)
    args = parser.parse_args()
    if args.photorec is None:
        parser.error("provide --photorec or set REFERENCE_BIN")
    if args.output.exists():
        parser.error("output already exists")
    rescue = args.rescue.resolve(strict=True)
    photorec = args.photorec.resolve(strict=True)
    rows = []
    with tempfile.TemporaryDirectory() as home:
        os.environ.update(HOME=home, TERM="xterm", LC_ALL="C", TZ="UTC")
        for path in (rescue, photorec):
            print(path.name, sha(path.read_bytes()))
        for family, original in originals().items():
            for layout in LAYOUTS:
                try:
                    rows.append(compare(photorec, rescue, family, original, layout))
                except Exception as exc:
                    raise RuntimeError(f"{family} {layout}") from exc
    save(args.output, rows)
    for name in ("photorec", "photorec_bf", "rescue", "rescue_fragments"):
        print(name, dict(Counter(row[name] for row in rows)))


if __name__ == "__main__":
    main()
