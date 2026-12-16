"""Compare saved PhotoRec and Rescue files for isolated recovery registrations."""
import argparse
from collections import Counter, defaultdict
from contextlib import chdir
import json
import os
from pathlib import Path
import tempfile
import xml.etree.ElementTree as ET

from compare import REPO, findings, registration_probe, run, save, sha

SECTOR = 512
START = 4096
LEAD = 65536
BOUNDARY = START + LEAD + 16384
# Known 1x1 PNG from tests/photorec_cmd.rs, used before and after each probe.
PNG = bytes.fromhex(
    "89504e470d0a1a0a0000000d4948445200000001000000010802000000907753de"
    "0000000c49444154789c63f8ffff3f0005fe02fe0def46b80000000049454e44ae426082"
)


def fixture(rule, noise=False):
    lead = registration_probe(rule, noise)
    data = bytearray(160 * 1024)
    data[START:START + len(lead)] = lead
    data[START + LEAD:BOUNDARY] = b"\xa5" * (BOUNDARY - START - LEAD)
    for start in (SECTOR, BOUNDARY):
        data[start:start + len(PNG)] = PNG
    return bytes(data)


def collect(outputs, start, path, size):
    data = path.read_bytes()
    if start in outputs or len(data) != size or not data:
        raise ValueError(f"duplicate offset or inconsistent output at {start} in {path}")
    outputs[start] = (path.suffix[1:], data)
    return data


def reference(photorec, src, hints):
    selectors = "".join(f"{hint},enable," for hint in sorted(hints | {"png"}))
    script = (f"partition_none,fileopt,everything,disable,{selectors}"
              f"blocksize,{SECTOR},wholespace,search")
    run(photorec, "/d", "c", "/cmd", src, script)
    folder = Path("c.1")
    report = folder / "report.xml"
    outputs = {}
    paths = {report}
    for obj in ET.parse(report).findall(".//fileobject"):
        start = int(obj.find("byte_runs/byte_run").attrib["img_offset"])
        path = folder / obj.findtext("filename")
        paths.add(path)
        collect(outputs, start, path, int(obj.findtext("filesize")))
    if paths != set(folder.iterdir()) or Path("c.2").exists():
        raise ValueError("incomplete PhotoRec report")
    return outputs


def candidate(rescue, src, key, mode):
    folder = Path("rust")
    formats = ",".join(sorted({key, "png"}))
    hits = findings(rescue, "recover", src, "-o", folder, mode, "--threads", "1",
                    "--alignment", str(SECTOR), "--formats", formats)
    outputs = {}
    for hit in hits:
        data = collect(outputs, hit["offset"], folder / hit["filename"], hit["size"])
        if hit["sha256"] != sha(data):
            raise ValueError("Rescue event hash differs from disk")
    if not json.loads(run(rescue, "--json", "--quiet", "verify", folder))["completed"]:
        raise ValueError("incomplete Rescue verification")
    return outputs, {hit["offset"]: hit["integrity"] for hit in hits}


def classify(c, rust):
    if c is None:
        return "Rescue only" if rust else "neither"
    if rust is None:
        return "PhotoRec only"
    if c[1] != rust[1]:
        return "different bytes"
    return "same" if c[0] == rust[0] else "different suffix"


def compare(index, rule, hints, photorec, rescue, mode, noise=False):
    image = fixture(rule, noise)
    with tempfile.TemporaryDirectory() as tmp, chdir(tmp):
        src = Path("probe.dd")
        src.write_bytes(image)
        src.chmod(0o400)
        c = reference(photorec, src, hints)
        if src.read_bytes() != image:
            raise ValueError("PhotoRec modified the input")
        rust, integrity = candidate(rescue, src, rule["key"], mode)
        if src.read_bytes() != image:
            raise ValueError("Rescue modified the input")
    rows = []
    for start in sorted({START, SECTOR, BOUNDARY} | c.keys() | rust.keys()):
        if start in (SECTOR, BOUNDARY) and c.get(start) == rust.get(start) == ("png", PNG):
            continue
        role = {START: "probe", SECTOR: "control", BOUNDARY: "boundary"}.get(start, "extra")
        row = dict(index=index, key=rule["key"], hint=rule["hint"], callback=rule["callback"],
                   role=role, offset=start, result=classify(c.get(start), rust.get(start)))
        for name, outputs in (("photorec", c), ("rescue", rust)):
            ext, data = outputs.get(start, ("", b""))
            row[name + "_ext"] = ext
            row[name + "_bytes"] = len(data) if data else ""
            row[name + "_sha256"] = sha(data) if data else ""
        row["integrity"] = integrity.get(start, "")
        rows.append(row)
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="new CSV file")
    parser.add_argument("--rescue", type=Path, default=REPO / "target/release/rescue")
    reference_bin = os.environ.get("REFERENCE_BIN")
    parser.add_argument("--photorec", type=Path, help="trusted PhotoRec binary",
                        default=Path(reference_bin) / "photorec" if reference_bin else None)
    parser.add_argument("--photorec-compat", action="store_true",
                        help="enable the opt-in fallback reader and original suffixes")
    parser.add_argument("--noise", action="store_true", help="overlay the magic on deterministic pseudorandom bytes")
    args = parser.parse_args()
    mode = "--photorec-compat" if args.photorec_compat else "--extended"
    print("scan mode", mode)
    if args.photorec is None:
        parser.error("provide --photorec or set REFERENCE_BIN")
    if args.output.exists():
        parser.error("output already exists")
    rescue = args.rescue.resolve(strict=True)
    photorec = args.photorec.resolve(strict=True)
    inventory = REPO / "src/signatures.json"
    rules = json.loads(inventory.read_bytes())
    # A single Rescue key may cover two case-sensitive PhotoRec hints (db and DB).
    families = defaultdict(set)
    for rule in rules:
        if rule["recover"]:
            families[rule["key"]].add(rule["hint"])
    rows = []
    with tempfile.TemporaryDirectory() as home:
        os.environ.update(HOME=home, TERM="xterm", LC_ALL="C", TZ="UTC")
        for path in (rescue, photorec, inventory):
            print(path.name, sha(path.read_bytes()))
        for index, rule in enumerate(rules):
            if rule["recover"]:
                try:
                    rows.extend(compare(index, rule, families[rule["key"]], photorec, rescue, mode, args.noise))
                except Exception as exc:
                    raise RuntimeError(f"registration {index} ({rule['hint']})") from exc
    save(args.output, rows)
    for role in ("probe", "extra", "control", "boundary"):
        counts = Counter(r["result"] for r in rows if r["role"] == role)
        print(role, sum(counts.values()), dict(counts))


if __name__ == "__main__":
    main()
