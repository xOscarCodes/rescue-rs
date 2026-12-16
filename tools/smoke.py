"""Verify fragmented recovery and tamper detection with a standalone release CLI."""
import gzip
import hashlib
import json
from pathlib import Path
import random
import subprocess
import sys
import tempfile

binary = (Path(sys.argv[1]) if len(sys.argv) > 1 else
          Path("target/release/rescue" + (".exe" if sys.platform == "win32" else ""))).resolve()


def run(*args, expected=0):
    result = subprocess.run([str(binary), "--quiet", "--json", *args],
                            cwd=directory, capture_output=True, text=True, timeout=120)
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
