"""Reproduce the 21 checked header disagreements with nonempty fixtures.

Each case starts with the registered signature. Run in a temporary directory
because fidentify may create a log. See docs/variant-checks.md for scope.
"""
import argparse
import json
import lzma
import plistlib
import subprocess
import tarfile
import tempfile
import zlib
from pathlib import Path
from struct import pack

RULES = json.loads((Path(__file__).resolve().parents[1] / "src/signatures.json").read_bytes())


def tiled_exr(mode):
    # Uncompressed 3x2 HALF luminance, 2x2 tiles, full required header.
    def attr(name, kind, value):
        return name + b"\0" + kind + b"\0" + pack("<I", len(value)) + value

    rect = pack("<4i", 0, 0, 2, 1)
    header = (
        pack("<II", 20000630, 0x202)
        + attr(b"channels", b"chlist", b"Y\0" + pack("<4i", 1, 0, 1, 1) + b"\0")
        + attr(b"compression", b"compression", b"\0")
        + attr(b"dataWindow", b"box2i", rect)
        + attr(b"displayWindow", b"box2i", rect)
        + attr(b"lineOrder", b"lineOrder", b"\0")
        + attr(b"pixelAspectRatio", b"float", pack("<f", 1))
        + attr(b"screenWindowCenter", b"v2f", bytes(8))
        + attr(b"screenWindowWidth", b"float", pack("<f", 1))
        + attr(b"tiles", b"tiledesc", pack("<IIB", 2, 2, mode)) + b"\0"
    )
    levels = [(0, 0, 3, 2)]
    if mode == 0x11:  # mip, rounded up
        levels.extend([(1, 1, 2, 1), (2, 2, 1, 1)])
    elif mode == 2:  # rip, rounded down
        levels.extend([(1, 0, 1, 2), (0, 1, 3, 1), (1, 1, 1, 1)])
    chunks = []
    for lx, ly, width, height in levels:
        for x in range((width + 1) // 2):
            data = pack("<e", 0.5) * (min(2, width - 2 * x) * height)
            chunks.append(pack("<5i", x, 0, lx, ly, len(data)) + data)
    table = b""
    offset = len(header) + len(chunks) * 8
    for chunk in chunks:
        table += pack("<Q", offset)
        offset += len(chunk)
    return header + table + b"".join(chunks)


def fbx(version):
    name = b"FBXHeaderExtension"
    fields = "<QQQB" if version >= 7500 else "<IIIB"
    data = b"Kaydara FBX Binary  \0\x1a\0" + pack("<I", version)
    null = pack(fields, 0, 0, 0, 0)
    end = len(data) + len(null) * 2 + len(name)
    data += pack(fields, end, 0, 0, len(name)) + name + null + null
    data += bytes.fromhex("fabcab09d0c8d466b176fb831cf7267e")
    data += bytes(16 - len(data) % 16) + pack("<II", 0, version) + bytes(120)
    return data + bytes.fromhex("f85a8c6adef5d97eece90ce3758f290b")


def media(video):
    source = ["ffmpeg", "-v", "error", "-nostdin"]
    if video:
        source += ["-f", "lavfi", "-i", "testsrc2=size=96x64:rate=4"]
    source += ["-f", "lavfi", "-i", "sine=frequency=500:sample_rate=8000",
               "-t", "1", "-threads", "1", "-fflags", "+bitexact"]
    options = (["-c:v", "libtheora", "-c:a", "libvorbis", "-f", "ogg"] if video
               else ["-c:a", "flac", "-f", "flac"])
    return subprocess.check_output(source + options + ["-"], timeout=30)


def decode(data):
    subprocess.run(["ffmpeg", "-v", "error", "-xerror", "-i", "-", "-f", "null", "-"],
                   input=data, timeout=30, check=True)


def fixtures():
    yield 56, "che", (b"Compucon EOS Design File\0" + pack("<16sIII", b"First", 5, 0, 0)
                      + b"hello" + pack("<16sIII", b"ConnectionInfo", 3, 0, 0) + b"end")
    for mode in [0, 0x11, 2]:
        image = tiled_exr(mode)
        yield 132, "exr", image
    for version in [7400, 7500]:
        yield 140, "fbx", fbx(version)
    yield 144, "fds", b"FDS\x1a\x01".ljust(16, b"\0") + b"\x01*NINTENDO-HVC*".ljust(65500, b"\0")
    stream = media(False)
    decode(stream)
    yield 150, "flac", stream
    pos = 4
    while True:
        final = stream[pos] >= 128
        pos += 4 + int.from_bytes(stream[pos + 1:pos + 4], "big")
        if final:
            break
    short = b"fLaC\x80" + stream[5:42] + stream[pos:]
    decode(short)
    yield 151, "flac", short
    payload = b"hello world" * 12
    coded = lzma.compress(payload, format=lzma.FORMAT_RAW,
                          filters=[dict(id=lzma.FILTER_LZMA1, dict_size=4096)])
    member = b"LZIP\x01\x0c" + coded + pack("<IQQ", zlib.crc32(payload), len(payload), 26 + len(coded))
    yield 256, "lz", member * 2
    header = pack(">HHHBBIIIIB", 0x1040, 0x20a0, 0x0940, 1, 3, 0x1000, 0o100644, 1, 0, 0)
    yield 268, "lzo", (b"\x89LZO\0\r\n\x1a\n" + header
                       + pack(">III", zlib.crc32(header), len(payload), len(payload))
                       + payload + bytes(4))
    yield 331, "nes", b"NES\x1a\x01\x01".ljust(16, b"\0") + bytes(range(256)) * 96
    video = media(True)
    decode(video)
    yield 336, "ogv", video
    for index, major, minor, lengths in [(344, 1, 0, (60, 32)), (345, 2, 4, (32, 60))]:
        yield index, "pcap", (pack("<IHH4I", 0xa1b2c3d4, major, minor, 0, 0, 32, 1)
                              + pack("<4I", 1577836800, 1234, *lengths) + bytes(range(32)))
    yield 355, "plist", plistlib.dumps(dict(items=list(range(45))), fmt=plistlib.FMT_BINARY)
    for index, tag in [(403, b"II"), (404, b"MM")]:
        yield index, "qxp", (b"\0\0" + tag + b"XPR3\x01\x04\x01\x04").ljust(512, b"\0")
    entry = tarfile.TarInfo("hello.txt")
    entry.size = len(payload)
    for index, style in [(453, tarfile.USTAR_FORMAT), (454, tarfile.GNU_FORMAT)]:
        header = bytearray(entry.tobuf(format=style))
        if style == tarfile.GNU_FORMAT:
            header[124:136] = b"\x80" + len(payload).to_bytes(11, "big")
            header[148:156] = b" " * 8
            header[148:156] = b"%06o\0 " % sum(header)
        if tarfile.TarInfo.frombuf(header, "ascii", "strict").size != len(payload):
            raise ValueError("invalid test archive")
        yield index, "tar", header + payload.ljust(512, b"\0") + bytes(1024)
    yield 538, "html", b"\n<!DOCTYPE html>\n<html><body>Hello</body></html>\n"
    xml = '<?xml version="1.0" encoding="UTF-16"?><root>\U0001f30d</root>\r\n'
    yield 557, "xml", b"\xff\xfe" + xml.encode("utf-16-le")
    yield 562, "mol2", (b"@<TRIPOS>MOLECULE\nExample\n1 0 0 0 0\nSMALL\nNO_CHARGES\n\n"
                        b"@<TRIPOS>ATOM\n1 He 0.0 0.0 0.0 He\n")
    yield 733, "vault", (b"SafeBootEncVol1\0\1\1" + bytes(2048)
                         + b"8e197420-95e4-4633-a34f-4afd60dabdd7\0")


def compare(rescue, reference, folder):
    failed = set()
    seen = set()
    for number, (index, extension, data) in enumerate(fixtures()):
        rule = RULES[index]
        if not data.startswith(bytes.fromhex(rule["hex"]), rule["offset"]):
            raise ValueError(f"wrong registration {index}")
        seen.add(index)
        name = str(index)
        (folder / name).write_bytes(data)
        if extension == "exr":
            # EXR readers may seek to individual tile offsets.
            path = folder / "sample.exr"
            path.write_bytes(data)
            subprocess.run(["ffmpeg", "-v", "error", "-xerror", "-i", path, "-f", "null", "-"],
                           timeout=30, check=True)
        label = subprocess.check_output([reference, "+" + rule["hint"], "--check", name],
                                        cwd=folder, text=True, timeout=10).split(": ")[1].split()[0]
        out = folder / f"recovered-{number}"
        events = subprocess.check_output([rescue, "recover", "-o", out, "--quiet", "--json", "--extended",
                                          "--formats", rule["key"], name], cwd=folder,
                                         text=True, timeout=10)
        hits = [e["data"] for e in map(json.loads, events.splitlines()) if e["event"] == "found"]
        results = [(h["offset"], h["size"], h["extension"]) for h in hits]
        print(index, len(data), label, results)
        if label != extension or results != [(0, len(data), extension)]:
            failed.add(index)
        elif (out / hits[0]["filename"]).read_bytes() != data:
            raise ValueError(f"recovered bytes differ for registration {index}")
    if failed or len(seen) != 21:
        raise SystemExit(f"Checked {len(seen)} registrations. Mismatches {sorted(failed)}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rescue", type=Path)
    parser.add_argument("fidentify", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as directory:
        compare(args.rescue.resolve(), args.fidentify.resolve(), Path(directory))
