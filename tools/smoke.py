"""Verify fragmented recovery and tamper detection with a standalone release CLI."""
import gzip
import hashlib
import json
from pathlib import Path
import random
import runpy
import py_compile
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

from compare_fragments import check_mapping, fixture, originals

binary = (Path(sys.argv[1]) if len(sys.argv) > 1 else
          Path("target/release/rescue" + (".exe" if sys.platform == "win32" else ""))).resolve()


def run(*args, expected=0):
    result = subprocess.run([str(binary), "--quiet", "--json", *args],
                            cwd=Path(directory).resolve(), capture_output=True, text=True, timeout=120)
    if result.returncode != expected:
        raise RuntimeError((args, result.returncode, result.stderr))
    return [json.loads(line) for line in result.stdout.splitlines()]


with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    original = gzip.compress(random.Random(9181).randbytes(6144), mtime=0)
    raw = b"IMAGE" + original[:1024] + bytes([0x67]) * 512 + original[1024:] + b"tail"
    image = root / "sample.dd"
    image.write_bytes(raw)
    events = run("recover", "sample.dd", "--fragments", "--formats", "gz",
                 "--threads", "2", "--chunk-size", "1024", "-o", "saved")
    assert events[-1]["data"]["fragmented"] == 1
    record = events[0]["data"]
    assert record["fragments"] == [{"offset": 5, "size": 1024},
                                    {"offset": 1541, "size": len(original)-1024}]
    output = root / "saved" / record["filename"]
    assert record["sha256"] == hashlib.sha256(original).hexdigest()
    assert output.read_bytes() == original
    assert run("verify", "saved")[0]["completed"]
    output.write_bytes(b"changed")
    assert run("verify", "saved", expected=1)[0]["failed"] == 1
    assert image.read_bytes() == raw
    print("Fragment recovery and tamper detection passed.")

    # Acquisition copies physical bytes. A complete result is immutable.
    aep = b"RIFX\x00\x00\x00\x0cEgg!LIST\x00\x00\x00\x00"
    pbm = b"P1\n# plain\n3 2\n011\n1 0 1\n"
    packed = bytes(1021) + aep + bytes(2245) + pbm + bytes(125)
    (root / "variants.dd").write_bytes(packed)
    summary = run("acquire", "variants.dd", "-o", "copy")[-1]["data"]
    assert summary["failed_sectors"] == 0
    assert summary["sha256"] == hashlib.sha256(packed).hexdigest()
    run("acquire", "variants.dd", "-o", "copy", "--resume", expected=1)
    assert (root / "copy/image.dd").read_bytes() == packed
    args = ("scan", "copy/image.dd", "--formats", "pnm,riff", "--chunk-size", "1024")
    assert run(*args)[-1]["data"]["files"] == 0
    records = [item["data"] for item in run(*args, "--extended") if item["event"] == "found"]
    assert [(r["offset"], r["size"], r["extension"]) for r in records] == [
        (1021, len(aep), "aep"), (3286, len(pbm), "pbm")]
    print("Image acquisition and supplemental format discovery passed.")

    # Recover a file whose middle and first pieces precede the on-disk header.
    parts = [original[2000:4100], original[4100:], original[:2000]]
    (root / "pieces.dd").write_bytes(b"".join(parts))
    spans = [{"offset": sum(map(len, parts[:i])), "size": len(part)}
             for i, part in enumerate(parts)]
    (root / "pieces.json").write_text(json.dumps(spans), encoding="utf8")
    result = run("assemble", "pieces.dd", "--map", "pieces.json", "--reorder",
                 "--sha256", record["sha256"], "-o", "assembled.gz")[0]
    assert result["orders_checked"] == 6 and result["digest_matched"]
    assert (root / "assembled.gz").read_bytes() == original
    print("Out-of-order fragment reconstruction passed.")

    if (3, 5) <= sys.version_info[:2] <= (3, 14) and sys.implementation.name == "cpython":
        source = root / "module.py"
        source.write_text("def sample(x): return 3 * x\n", encoding="utf8")
        code = Path(py_compile.compile(str(source), doraise=True)).read_bytes()
        (root / "cache.dd").write_bytes(b"prefix" + code + bytes(85))
        hit = run("scan", "cache.dd", "--extended", "--formats", "pyc")[0]["data"]
        assert (hit["offset"], hit["size"], hit["integrity"]) == (6, len(code), "structural")
        print("CPython cache boundary passed.")

    source_sample = Path(__file__).resolve().parents[1] / "examples" / "sample"
    truth = json.loads((source_sample / "expected.json").read_bytes())
    packed = gzip.decompress((source_sample / "image.dd.gz").read_bytes())
    (root / "demo.dd").write_bytes(packed)
    recovered = run("recover", "demo.dd", "-o", "demo-files", "--threads", "4")
    hits = [item["data"] for item in recovered if item["event"] == "found"]
    assert len(hits) == len(truth) == 13
    for hit, (offset, ext, size, digest) in zip(hits, truth):
        if ext == "tar":
            # The final 7680 optional padding bytes are outside the carve.
            size = 2560
            digest = "ba36d9747e93d9be6b16fbe82bb2951a30d26b3dd48a361a0bea3ad17e28d975"
        assert (hit["offset"], hit["size"], hit["sha256"]) == (offset, size, digest)
        assert (root / "demo-files" / hit["filename"]).read_bytes() == packed[offset:offset + size]
    assert run("verify", "demo-files")[0]["completed"]
    padded = run("recover", "demo.dd", "-o", "padded", "--extended", "--tar-blocking-factor", "20")
    padded_hits = [r["data"] for r in padded if r["event"] == "found"]
    assert [(r["offset"], r["size"], r["sha256"]) for r in padded_hits] == [
        (offset, size, digest) for offset, _, size, digest in truth]
    assert run("verify", "padded")[0]["completed"]
    print("All 13 release samples verified, including exact hashes with known TAR padding.")

    # Check the compatibility reader on an incomplete header across an actual
    # output, not just format discovery. No header-only match is verified.
    (root / "weak.dd").write_bytes(b"FDS\x1a" + bytes(1020))
    strict = run("scan", "weak.dd", "--formats", "fds", "--extended")
    assert strict[-1]["data"]["files"] == 0
    weak = run("recover", "weak.dd", "--formats", "fds", "--photorec-compat", "-o", "weak")
    estimate = weak[0]["data"]
    assert (estimate["extension"], estimate["size"], estimate["integrity"]) == ("fds", 16, "estimated")
    assert (root / "weak" / estimate["filename"]).read_bytes() == (root / "weak.dd").read_bytes()[:16]
    assert run("verify", "weak")[0]["completed"]
    print("PhotoRec compatibility requires explicit selection and labels estimates.")

    scheme = "partition_none,analyse"
    layout = run("/cmd", "demo.dd", scheme)[0]
    assert layout == run("testdisk", "demo.dd", scheme)[0]
    assert run("/nolog", "-lu", "demo.dd") == run("inspect", "--lba", "demo.dd")
    assert layout["partitions"][0]["size"] == len(packed)
    pick = "partition_none,fileopt,everything,disable,png,enable,search"
    selected = run("/d", "selected", "/cmd", "demo.dd", pick)
    assert selected[-1]["data"]["files"] == 1
    png_hit = next(hit for hit in hits if hit["extension"] == "png")
    assert selected[0]["data"]["sha256"] == png_hit["sha256"]
    assert run("verify", "selected")[0]["completed"]
    assert (root / "demo.dd").read_bytes() == packed
    stamp = ("#1\nignored device.dd partition_none,255,blocksize,512,fileopt,everything,"
             "disable,png,enable,options,paranoid,keep_corrupted_file_no,"
             "wholespace,search,status=ext2_off,inter\n0-32767\n").encode()
    (root / "saved.ses").write_bytes(stamp + bytes(40960))
    session = run("recover", "demo.dd", "--photorec-session", "saved.ses",
                  "--sector-size", "512", "-o", "remaining-session")
    assert session[-1]["data"]["files"] == 1
    assert session[0]["data"]["sha256"] == png_hit["sha256"]
    assert run("verify", "remaining-session")[0]["completed"]
    assert (root / "saved.ses").read_bytes() == stamp + bytes(40960)
    print("TestDisk analysis, scripted selection and PhotoRec session import passed.")
    copy = run("/d", "slot.dd", "/cmd", "demo.dd", "partition_none,advanced,copy")
    assert copy[-1]["event"] == "summary"
    assert copy[-1]["data"]["sha256"] == hashlib.sha256(packed).hexdigest()
    assert (root / "slot.dd").read_bytes() == packed
    labels = run("fidentify", "/check", "+jpg", "+png", "demo-files")
    typed = [r["identification"] for r in labels if r["identification"]]
    assert sorted(t["extension"] for t in typed) == ["jpg", "png"]
    assert all(t["size"] == t["file_size"] for t in typed)
    # A QCOW header may have a C label with no usable payload or boundary.
    (root / "header.raw").write_bytes(b"QFI\xfb\0\0\0\x02" + b"\xa5" * 504)
    label = run("fidentify", "/check", "+cow", "header.raw")[0]["identification"]
    assert label["extension"] == "cow" and label["integrity"] is None and label["size"] is None
    print("Classic TestDisk listing, image export and checked fidentify selection passed.")

    # The release executable contains the MCP server. Listing files is a
    # synchronous tool, so EOF can never race a foreground recovery here.
    frames = [
        {"method": "initialize", "id": 1, "params": {"protocolVersion": "2025-11-25"}},
        {"method": "notifications/initialized"},
        {"method": "tools/list", "id": 2},
        {"method": "tools/call", "id": 3, "params": {"name": "rescue_files"}},
    ]
    requests = "".join(json.dumps(dict(v, jsonrpc="2.0")) + "\n" for v in frames)
    reply = subprocess.run([str(binary), "mcp", "--source-root", str(root)],
                           input=requests, text=True, encoding="utf-8", capture_output=True,
                           timeout=30, check=True)
    init, catalog, files = [json.loads(v)["result"] for v in reply.stdout.splitlines()]
    assert init["protocolVersion"] == "2025-11-25"
    tools = {item["name"] for item in catalog["tools"]}
    assert {"rescue_scan", "rescue_identify", "rescue_inspect", "rescue_testdisk"} <= tools
    assert not {"rescue_recover", "rescue_clear_mbr", "rescue_train", "rescue_testdisk_copy"} & tools
    assert "demo.dd" in {f["name"] for f in files["structuredContent"]["entries"]}
    print("Standalone MCP discovery and read-only permissions passed.")

    run("recover", "demo.dd", "-o", "limited", "--max-files", "3", expected=1)
    replay = run("recover", "demo.dd", "-o", "complete", "--continue-from", "limited")
    assert replay[-1]["data"]["files"] == 13
    assert (root / "demo-files/manifest.jsonl").read_bytes() == (root / "complete/manifest.jsonl").read_bytes()
    assert run("organize", "complete", "-o", "named")[-1]["data"]["files"] == 13
    assert run("verify", "named")[0]["completed"]
    assert run("dfxml", "named", "-o", "files.xml")[0]["files"] == 13
    xml = ET.parse(root / "files.xml")
    assert len(xml.findall("fileobject")) == 13
    print("Carving continuation, metadata-based copies and DFXML export passed.")

    # Exercise the same multi-run layouts used to seed the image fuzz target.
    generator = source_sample.parents[1] / "fuzz" / "seed_fragments.py"
    png = runpy.run_path(str(generator))["seed"](root / "seeds")
    for case, offsets in [("gaps", [0, 1024, 2048]), ("reordered", [0, 2048, 512])]:
        hit = run("recover", f"seeds/png-{case}", "--fragments", "--formats",
                  "png", "--chunk-size", "1024", "-o", case)[0]["data"]
        assert [part["offset"] for part in hit["fragments"]] == offsets
        assert (root / case / hit["filename"]).read_bytes() == png
        assert run("verify", case)[0]["completed"]
    print("Three-run PNG recovery passed in both physical orders.")

    # Check byte content and physical runs in the packaged executable on every host.
    sectors = (49, 15, 23, 8)
    for family, data in originals().items():
        src = root / f"scattered-{family}.dd"
        source = fixture("scattered", data, sectors)
        src.write_bytes(source)
        dest = "pieces-" + family
        events = run("recover", src.name, "--alignment", "512", "--fragments",
                     "--formats", family, "-o", dest)
        assert events[-1]["data"]["files"] == 1, (family, events[-1])
        hit = events[0]["data"]
        check_mapping(hit, sectors, len(data))
        assert (root / dest / hit["filename"]).read_bytes() == data
        assert src.read_bytes() == source
        assert run("verify", dest)[0]["completed"]
    print("Four scattered sectors recovered exactly in JPEG, PNG, Ogg, gzip and ZIP.")
