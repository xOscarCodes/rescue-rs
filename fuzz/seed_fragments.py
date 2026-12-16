"""Seed the image target with recoverable synthetic multi-run PNGs."""
from pathlib import Path
import random
import struct
import zlib


def chunk(kind, data=b""):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))


def seed(directory):
    directory.mkdir(parents=True, exist_ok=True)
    row = random.Random(346).randbytes(1387)
    header = struct.pack(">IIBBBBB", len(row), 1, 8, 0, 0, 0, 0)
    png = (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
           + chunk(b"IDAT", zlib.compress(b"\0" + row)) + chunk(b"IEND"))
    assert 1024 < len(png) <= 1536
    for name, order in [("gaps", (0, 2, 4)), ("reordered", (0, 4, 1))]:
        disk = bytearray([0x55] * 2560)
        for i, sector in enumerate(order):
            part = png[i * 512:i * 512 + 512]
            disk[sector * 512:sector * 512 + len(part)] = part
        (directory / ("png-" + name)).write_bytes(disk)
    return png


if __name__ == "__main__":
    seed(Path(__file__).parent / "corpus" / "image")
