"""Check trusted reports produced from the repository's 13-file demo image."""
import argparse
import gzip
import hashlib
import json
from pathlib import Path
import xml.etree.ElementTree as ET

SAMPLE = Path(__file__).resolve().parents[1] / "examples/sample"


def read_objects(report, directory, image, rescue):
    root = ET.parse(report).getroot()
    if root.tag != "dfxml" or root.get("xmloutputversion") != "1.0":
        raise ValueError(f"unexpected DFXML root in {report}")
    objects = {}
    for node in root.findall("fileobject"):
        name = node.findtext("filename")
        if not name or Path(name).name != name:
            raise ValueError("expected a simple filename in the demo report")
        length = int(node.findtext("filesize"))
        runs = node.findall("byte_runs/byte_run")
        first = int(runs[0].get("img_offset"))
        if first in objects:
            raise ValueError(f"duplicate start {first}")
        raw = bytearray()
        for run in runs:
            start, size = int(run.get("img_offset")), int(run.get("len"))
            if not (0 <= start < start + size <= len(image)):
                raise ValueError(f"invalid source range in {name}")
            if int(run.get("offset")) != len(raw):
                raise ValueError(f"invalid logical offset in {name}")
            if rescue and int(run.get("file_offset")) != len(raw):
                raise ValueError(f"inconsistent file_offset in {name}")
            raw.extend(image[start:start + size])
        data = (directory / name).read_bytes()
        if len(data) != length or raw[:length] != data:
            raise ValueError(f"cannot reconstruct {name} from the image")
        digest = hashlib.sha256(data).hexdigest()
        if rescue:
            if len(raw) != length or node.findtext("hashdigest[@type='sha256']") != digest:
                raise ValueError(f"incorrect length or SHA-256 for {name}")
        objects[first] = (length, digest)
    return objects


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("files", type=Path, help="Rescue recovery directory")
    parser.add_argument("report", type=Path, help="Rescue DFXML report")
    parser.add_argument("reference", type=Path, help="PhotoRec directory containing report.xml")
    args = parser.parse_args()
    image = gzip.decompress((SAMPLE / "image.dd.gz").read_bytes())
    known = {start: ext for start, ext, _, _ in json.loads((SAMPLE / "expected.json").read_bytes())}
    rust = read_objects(args.report, args.files, image, True)
    photo = read_objects(args.reference / "report.xml", args.reference, image, False)
    if rust.keys() != known.keys() or photo.keys() != known.keys():
        raise ValueError("reported file starts differ from the demo manifest")
    same = 0
    for pos, ext in known.items():
        if rust[pos] == photo[pos]:
            same += 1
        else:
            print(f"{ext} at {pos} differs. Rescue {rust[pos][0]} bytes, PhotoRec {photo[pos][0]} bytes")
    print(f"{len(known)} matching start offsets, {same} matching file hashes and lengths")


if __name__ == "__main__":
    main()
