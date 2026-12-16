"""Run the installed PhotoRec, fidentify, TestDisk and Rescue on generated images."""
import argparse
import bz2
from collections import Counter
from contextlib import chdir
import csv
import gzip
import hashlib
import json
import lzma
import os
from pathlib import Path
import platform
import plistlib
import py_compile
import re
import shutil
import struct
import subprocess
import tempfile
import uuid
import xml.etree.ElementTree as ET
import zipfile
import zlib

REPO = Path(__file__).resolve().parents[1]


def sha(data):
    return hashlib.sha256(data).hexdigest()


def registration_probe(rule, noise=False):
    """Place exactly one signature over zeroes or a repeatable pseudorandom background."""
    offset = rule["offset"]
    magic = bytes.fromhex(rule["hex"])
    if offset < 0 or offset + len(magic) > 65536:
        raise ValueError("registration exceeds the 64 KiB probe window")
    data = bytearray(hashlib.shake_256(b"rescue-registration-v1").digest(65536) if noise else 65536)
    data[offset:offset + len(magic)] = magic
    return bytes(data)


def run(*args):
    return subprocess.run(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          check=True, timeout=120).stdout.decode(errors="replace")


def save(path, rows):
    with path.open("w", newline="", encoding="utf8") as stream:
        writer = csv.DictWriter(stream, fieldnames=list(rows[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


def findings(rescue, *args):
    events = [json.loads(line) for line in run(rescue, "--quiet", "--json", *args).splitlines()]
    hits = [e["data"] for e in events if e["event"] == "found"]
    if events[-1]["data"]["files"] != len(hits):
        raise ValueError("missing Rescue records")
    return hits


def identify(folder, *args):
    labels = {}
    for line in run("fidentify", *args, folder).splitlines():
        name, value = line.split(": ", 1)
        label = value.split(" file_size=", 1)[0]
        labels[Path(name).name] = "" if label == "unknown" else label
    expected = {p.name for p in folder.iterdir()} if folder.is_dir() else {folder.name}
    if set(labels) != expected:
        raise ValueError(f"missing fidentify labels for {folder}")
    return labels


def classify(label, ext):
    if ext and label:
        return "same label" if ext == label else "different label"
    if ext:
        return "Rescue only"
    return "fidentify only" if label else "neither"


def compare_headers(rescue):
    rules = json.loads((REPO / "src/signatures.json").read_bytes())
    folder = Path("probes")
    folder.mkdir()
    for i, r in enumerate(rules):
        magic = bytes.fromhex(r["hex"])
        probe = bytes(r["offset"]) + magic
        if len(probe) > 65536:
            raise ValueError("probe larger than fixture")
        (folder / str(i)).write_bytes(probe.ljust(65536, b"\0"))
    labels = identify(folder)
    checked = identify(folder, "--check")
    rows = []
    for i, r in enumerate(rules):
        # Keep each input isolated. A previous match cannot hide the next probe.
        hits = findings(rescue, "scan", folder / str(i), "--extended", "--threads", "1")
        at_zero = [hit for hit in hits if hit["offset"] == 0]
        label = labels[str(i)]
        # fidentify enables every family by default. Ask for the source hint
        # separately because a 48-byte prefix of zeroes also matches Dovecot.
        hint = "+" + r["hint"]
        selected = identify(folder / str(i), hint)[str(i)]
        verified = identify(folder / str(i), hint, "--check")[str(i)]
        only = ""
        if r["recover"]:
            targeted = findings(rescue, "scan", folder / str(i), "--extended", "--threads", "1",
                                "--formats", r["key"])
            only = "|".join(h["extension"] for h in targeted if h["offset"] == 0)
        ext = "|".join(h["extension"] for h in at_zero)
        rows.append(dict(index=i, key=r["key"], callback=r["callback"], recover=int(r["recover"]),
                         fidentify=label, checked=checked[str(i)], rescue=ext,
                         integrity="|".join(h["integrity"] for h in at_zero), result=classify(label, ext),
                         hint=r["hint"], selected=selected, selected_checked=verified,
                         selected_rescue=only,
                         selected_result=classify(verified, only) if r["recover"] else ""))
    return rows


def demo():
    root = REPO / "examples/sample"
    image = gzip.decompress((root / "image.dd.gz").read_bytes())
    originals = {}
    for start, name, size, digest in json.loads((root / "expected.json").read_bytes()):
        data = image[start:start + size]
        if sha(data) != digest:
            raise ValueError(f"incorrect source hash for {name}")
        originals[start] = (name, data)
    return image, originals


def generated(demo_files):
    # Generate audio and video from the same input on each run. Avoid creation dates.
    folder = Path("media")
    folder.mkdir()
    sources = dict(demo_files.values())
    Path("input.wav").write_bytes(sources["wav"])
    Path("input.bmp").write_bytes(sources["bmp"])
    encoders = {
        "aiff": "pcm_s16be", "au": "pcm_s16be", "caf": "pcm_s16le", "flac": "flac",
        "mp3": "libmp3lame", "ogg": "libvorbis", "opus": "libopus", "wv": "wavpack",
        "m4a": "aac", "aac": "aac", "wma": "wmav2",
    }
    images = {"jp2": "jpeg2000", "tga": "targa", "pcx": "pcx", "ppm": "ppm",
              "pgm": "pgm", "pbm": "pbm", "exr": "exr", "dpx": "dpx", "ico": "bmp"}
    video = {"avi": "mjpeg", "mkv": "mpeg4", "mov": "mpeg4", "webm": "libvpx"}
    for ext, codec in (encoders | images | video).items():
        args = ["ffmpeg", "-v", "error", "-fflags", "+bitexact"]
        if ext in encoders:
            args += ["-i", "input.wav", "-c:a", codec, "-flags:a", "+bitexact"]
            if ext in ("opus", "wma"):
                args += ["-ar", "48000"]
        else:
            if ext in video:
                args += ["-loop", "1", "-framerate", "4"]
            args += ["-i", "input.bmp", "-c:v", codec, "-flags:v", "+bitexact",
                     "-frames:v", "4" if ext in video else "1"]
            if ext == "ico":
                args += ["-vf", "scale=64:64"]
        dest = folder / ("sample." + ext)
        run(*args, "-threads", "1", "-map_metadata", "-1", "-fflags", "+bitexact", dest)
        run("ffmpeg", "-v", "error", "-xerror", "-i", dest, "-f", "null", "-")
    payload = sources["bmp"]
    (folder / "sample.xz").write_bytes(lzma.compress(payload))
    (folder / "sample.bz2").write_bytes(bz2.compress(payload))
    (folder / "sample.rtf").write_bytes(b"{\\rtf1\\ansi Comparison document\\par "
                                        + b"A paragraph.\\par " * 100 + b"}")
    (folder / "sample.html").write_bytes(b"<!DOCTYPE html>\n<html><head><title>Demo</title></head>"
                                         b"<body>" + b"<p>Sample</p>\n" * 100 + b"</body></html>\n")
    (folder / "sample.plist").write_bytes(
        plistlib.dumps({"items": list(range(512))}, fmt=plistlib.FMT_BINARY))
    (folder / "sample.mid").write_bytes(
        b"MThd" + struct.pack(">IHHH", 6, 0, 1, 96) + b"MTrk"
        + struct.pack(">I", 12) + bytes.fromhex("00903c4060803c0000ff2f00"))
    cards = ["SIMPLE  =                    T", "BITPIX  =                    8",
             "NAXIS   =                    2", "NAXIS1  =                   16",
             "NAXIS2  =                   16", "END"]
    (folder / "sample.fits").write_bytes(
        "".join(card.ljust(80) for card in cards).ljust(2880).encode()
        + bytes(range(256)).ljust(2880, b"\0"))
    (folder / "sample.xml").write_bytes(
        b'<?xml version="1.0" encoding="UTF-8"?>\n<items>\n'
        + b"  <item>data</item>\n" * 100 + b"</items>\n")
    (folder / "sample.svg").write_bytes(
        b'<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20">\n'
        b'<circle cx="10" cy="10" r="8" fill="green"/>\n</svg>\n')
    (folder / "sample.ics").write_bytes(
        b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Rescue//Test//EN\r\n"
        b"BEGIN:VEVENT\r\nUID:sample@example.invalid\r\nDTSTAMP:20200101T000000Z\r\n"
        b"DTSTART:20200101T120000Z\r\nSUMMARY:Test\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n")
    (folder / "sample.ps").write_bytes(
        b"%!PS-Adobe-3.0\n%%Pages: 1\n%%EndComments\n%%Page: 1 1\n"
        b"20 20 moveto 90 90 lineto stroke\nshowpage\n%%EOF\n")
    (folder / "sample.txt").write_bytes(b"This is a text document.\n" * 100)
    (folder / "sample.eml").write_bytes(
        b"From: test@example.invalid\r\nTo: demo@example.invalid\r\n"
        b"Date: Wed, 1 Jan 2020 00:00:00 +0000\r\nSubject: Test\r\n\r\n"
        + b"Message body.\r\n" * 100)
    (folder / "sample.torrent").write_bytes(
        b"d8:announce20:http://example.test/4:infod6:lengthi3e4:name4:demo"
        b"12:piece lengthi16384e6:pieces20:" + hashlib.sha1(b"abc").digest() + b"ee")
    Path("sample.py").write_text("def square(x): return x * x\n")
    py_compile.compile("sample.py", cfile=str(folder / "sample.pyc"), doraise=True,
                       invalidation_mode=py_compile.PycInvalidationMode.CHECKED_HASH)
    with zipfile.ZipFile(folder / "sample.jar", "w") as jar:
        jar.writestr(zipfile.ZipInfo("META-INF/MANIFEST.MF"), b"Manifest-Version: 1.0\r\n\r\n")
        jar.writestr(zipfile.ZipInfo("notes.txt"), b"Read me.\n" * 100)

    originals = {}
    stride = 512 * 1024
    image = bytearray(stride * (len(list(folder.iterdir())) + 2))
    for index, path in enumerate(sorted(folder.iterdir()), 1):
        data = path.read_bytes()
        if not 0 < len(data) < stride:
            raise ValueError(f"unexpected size for {path}")
        start = index * stride
        originals[start] = (path.suffix[1:], data)
        image[start:start + len(data)] = data
    return bytes(image), originals


def record(prefix, offset, path, originals):
    actual = path.read_bytes()
    result = "extra"
    if offset in originals:
        expected = originals[offset][1]
        if actual == expected:
            result = "exact"
        elif actual.startswith(expected):
            result = "long"
        elif expected.startswith(actual):
            result = "short"
        else:
            result = "different"
    return {prefix + "_ext": path.suffix[1:], prefix + "_bytes": len(actual),
            prefix + "_sha256": sha(actual), prefix: result}


def compare_carves(rescue, case, image, originals):
    src = Path(case + ".dd")
    src.write_bytes(image)
    src.chmod(0o400)
    singles = Path(case + "-originals")
    singles.mkdir()
    for start, (_, original) in originals.items():
        (singles / str(start)).write_bytes(original)
    labels = identify(singles)
    checked = identify(singles, "--check")
    outputs = {}
    for prefix, flags in [("default", []), ("extended", ["--extended"]),
                          ("compat", ["--photorec-compat"]),
                          ("tar20", ["--extended", "--tar-blocking-factor", "20"])]:
        dest = Path(case + "-" + prefix)
        hits = findings(rescue, "recover", src, "-o", dest, *flags)
        if not json.loads(run(rescue, "--json", "--quiet", "verify", dest))["completed"]:
            raise ValueError(f"incomplete Rescue verification for {dest}")
        for hit in hits:
            key = (prefix, hit["offset"])
            if key in outputs:
                raise ValueError(f"duplicate output {key}")
            outputs[key] = record(*key, dest / hit["filename"], originals)
    run("photorec", "/d", case, "/cmd", src, "partition_none,search")
    dest = Path(case + ".1")
    report = ET.parse(dest / "report.xml")
    paths = set()
    for obj in report.findall(".//fileobject"):
        offset = int(obj.find("byte_runs/byte_run").attrib["img_offset"])
        path = dest / obj.findtext("filename")
        paths.add(path)
        key = ("photorec", offset)
        if key in outputs:
            raise ValueError(f"duplicate output {key}")
        outputs[key] = record(*key, path, originals)
    if paths != set(dest.iterdir()) - {dest / "report.xml"} or not paths:
        raise ValueError(f"incomplete PhotoRec report for {src}")
    if src.read_bytes() != image:
        raise ValueError(f"modified input {src}")
    rows = []
    for start in sorted(set(originals) | {start for _, start in outputs}):
        ext, data = originals.get(start, ("", b""))
        row = dict(image=case, offset=start, sample=ext, size=len(data) if ext else "",
                   sha256=sha(data) if ext else "", fidentify=labels.get(str(start), ""),
                   checked=checked.get(str(start), ""))
        for prefix in ("default", "extended", "compat", "tar20", "photorec"):
            row.update(outputs.get((prefix, start), {prefix + "_ext": "", prefix + "_bytes": "",
                                                     prefix + "_sha256": "",
                                                     prefix: "miss" if ext else ""}))
        rows.append(row)
    return rows


def layouts():
    # All positions and lengths in 512-byte sectors. Partitions contain no filesystem.
    sectors = 16384
    disk = bytearray(sectors * 512)
    yield "blank", disk, []
    known = [(2048, 2048), (8192, 4096)]

    def mbr(table, slot, kind, start, count):
        base = 512 * table
        disk[base + 510:base + 512] = b"\x55\xaa"
        struct.pack_into("<B3sB3sII", disk, base + 446 + 16 * slot, 0, b"\xfe\xff\xff",
                         kind, b"\xfe\xff\xff", start, count)

    mbr(0, 0, 0x83, *known[0])
    mbr(0, 1, 0x07, *known[1])
    yield "mbr", disk, known
    mbr(0, 1, 0x0f, 6144, 8192)
    mbr(6144, 0, 0x07, 2048, 4096)
    yield "logical", disk, known

    disk = bytearray(sectors * 512)
    mbr(0, 0, 0xee, 1, sectors - 1)
    entries = bytearray(128 * 128)
    linux = uuid.UUID("0fc63daf-8483-4772-8e79-3d69d8477de4").bytes_le
    for i, (start, length) in enumerate(known):
        struct.pack_into("<16s16sQQ", entries, i * 128, linux, uuid.UUID(int=i + 1).bytes_le,
                         start, start + length - 1)
    for header, other, table in [(1, sectors - 1, 2), (sectors - 1, 1, sectors - 33)]:
        base = header * 512
        disk[table * 512:table * 512 + len(entries)] = entries
        struct.pack_into("<8sIIIIQQQQ16sQIII", disk, base, b"EFI PART", 65536, 92, 0, 0,
                         header, other, 34, sectors - 34, uuid.UUID(int=3).bytes_le,
                         table, 128, 128, zlib.crc32(entries))
        struct.pack_into("<I", disk, base + 16, zlib.crc32(disk[base:base + 92]))
    yield "gpt", disk, known
    disk[512 + 16] ^= 1
    yield "gpt-bad-primary-crc", disk, known
    disk[512:1024] = bytes(512)
    yield "gpt-missing-primary", disk, known


def compare_partitions(rescue):
    rows = []
    for case, image, expected in layouts():
        path = Path(case + ".dd")
        path.write_bytes(image)
        path.chmod(0o400)
        output = run("testdisk", "-lu", path)
        if "Sector size:512" not in output or "Size in sectors" not in output:
            raise ValueError(output)
        other = []
        for line in output.split("Size in sectors", 1)[1].splitlines():
            match = re.match(r"^\s*\d*\s*[*PLEX]\s+(.+?)\s+(\d+)\s+(\d+)\s+(\d+)\b", line)
            if not match:
                if re.match(r"^\s*\d+\s+[*PLEX]\s", line):
                    raise ValueError(line)
                continue
            kind, first, last, size = match.groups()
            if int(last) - int(first) + 1 != int(size):
                raise ValueError(line)
            if not kind.lower().startswith("extended"):
                other.append((int(first), int(size)))
        layout = json.loads(run(rescue, "inspect", "--json", path))
        rust = []
        for part in layout["partitions"]:
            if part["offset"] % 512 or part["size"] % 512:
                raise ValueError(f"non-sector range in {case}")
            rust.append((part["offset"] // 512, part["size"] // 512))
        if path.read_bytes() != image:
            raise ValueError(f"modified input {path}")

        def ranges(pairs):
            return " ".join(f"{first}+{size}" for first, size in sorted(pairs))

        rows.append(dict(image=case, expected=ranges(expected), rescue=ranges(rust),
                         testdisk=ranges(other), rescue_scheme=layout["scheme"],
                         rescue_match=int(sorted(rust) == expected),
                         testdisk_match=int(sorted(other) == expected)))
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="a new directory for comparison tables")
    parser.add_argument("--rescue", type=Path, default=REPO / "target/release/rescue")
    args = parser.parse_args()
    output = args.output.resolve()
    if output.exists():
        parser.error("output must be a new directory")
    rescue = args.rescue.resolve(strict=True)
    # Preserve paths such as PATH=../testdisk/src:$PATH across chdir.
    os.environ["PATH"] = os.pathsep.join(str(Path(p).resolve()) for p in os.get_exec_path())
    for tool in ("fidentify", "testdisk", "photorec", "ffmpeg"):
        if not shutil.which(tool):
            parser.error("missing from PATH: " + tool)
    with tempfile.TemporaryDirectory() as tmp, chdir(tmp):
        # Keep reference logs, session files and custom signature lookups isolated.
        os.environ.update(TERM="xterm", LC_ALL="C", TZ="UTC", HOME=tmp)
        versions = {
            "python": platform.python_version(),
            "rescue": run(rescue, "--version").strip(),
            "rescue_sha256": sha(rescue.read_bytes()),
            "ffmpeg": run("ffmpeg", "-version").splitlines()[0],
            "registrations_sha256": sha((REPO / "src/signatures.json").read_bytes()),
        }
        for tool in ("photorec", "testdisk", "fidentify"):
            versions[tool] = [line for line in run(tool, "--version").splitlines()
                              if line.startswith(("Version:", "Compiler:", "ext2fs lib:",
                                                  "libjpeg:", "iconv support:"))]
        demo_image, originals = demo()
        carves = compare_carves(rescue, "demo", demo_image, originals)
        carves.extend(compare_carves(rescue, "generated", *generated(originals)))
        partitions = compare_partitions(rescue)
        headers = compare_headers(rescue)
        output.mkdir(parents=True)
        (output / "versions.json").write_text(json.dumps(versions, indent=2) + "\n")
        save(output / "carves.csv", carves)
        save(output / "partitions.csv", partitions)
        save(output / "headers.csv", headers)
    for mode in ("default", "extended", "compat", "tar20", "photorec"):
        print(mode, dict(Counter(r[mode] for r in carves if r[mode])))
    for mode in ("rescue", "testdisk"):
        print(mode, sum(r[mode + "_match"] for r in partitions), "of", len(partitions), "layouts")
    print("headers", dict(Counter(r["result"] for r in headers)))
    print("selected, checked", dict(Counter(r["selected_result"] for r in headers if r["recover"])))


if __name__ == "__main__":
    main()
