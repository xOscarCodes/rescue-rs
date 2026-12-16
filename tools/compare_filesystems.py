"""Compare TestDisk and Rescue on populated, unmounted Linux image fixtures."""
import argparse
import csv
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

if __package__:
    from .fixture_exfat import populate_exfat
else:
    from fixture_exfat import populate_exfat

EXFAT_CLUSTERS = {f"exfat-{k}k": k << 10 for k in (4, 8, 32)}
SIZES_MIB = {"fat12": 2, "fat16": 32, "fat32": 64, "ext2": 32, "ext3": 32,
             "ext4": 32, "ntfs": 32, **dict.fromkeys(EXFAT_CLUSTERS, 64)}
FIXTURE_TOOLS = ("mcopy", "mdel", "mkfs.fat", "mke2fs", "debugfs", "mkntfs", "ntfscp",
                 "mkfs.exfat", "fsck.exfat")
NTFS_SYSTEM = {"/$Extend/$Quota", "/$Extend/$ObjId", "/$Extend/$Reparse"}
DELETED = ("GONE.TXT", "DELETED.BIN")
LIST = "partition_none,advanced,list,recursive,fullpathname,filecopy"
UNDELETE = "partition_none,advanced,undelete,allundelete"


def run(cwd, *cmd):
    result = subprocess.run(cmd, cwd=cwd, stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=60)
    if result.returncode:
        raise RuntimeError(f"{cmd} failed ({result.returncode}): {result.stderr[-1000:]!r}")
    return result.stdout.decode("utf-8")


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def populate_from_source(folder, image, fs, files, helper):
    source = folder / "source"
    (source / "DIR").mkdir(parents=True)
    for name, payload in files.items():
        (source / name).write_bytes(payload)
    if fs.startswith("fat"):
        run(folder, "mkfs.fat", "-F", fs[3:], image)
        run(folder, "mcopy", "-si", image, *sorted(source.iterdir()), "::/")
        run(folder, "mdel", "-i", image, *("::/" + name for name in DELETED))
    elif fs.startswith("ext"):
        run(folder, "mke2fs", "-q", "-t", fs, "-b", "1024", "-d", source, image)
        if run(folder, "debugfs", "-R", "bmap /SPARSE.BIN 32", image).strip() != "0":
            raise ValueError(f"{fs} fixture did not create a sparse hole")
        for name in DELETED:
            run(folder, "debugfs", "-w", "-R", "rm " + name, image)
    else:
        run(folder, "mkntfs", "-FQ", "-c", "4096", image)
        run(folder, helper, "mkdir")
        for name in files:
            run(folder, "ntfscp", image, source / name, "/" + name)
        run(folder, helper, "unlink")


def fixture(folder, fs, helper):
    image = folder / "volume.img"
    files = {
        "LIVE.TXT": b"An ordinary file.\n",
        "EMPTY.TXT": b"",
        "A long file name.txt": b"Text with a long name.\r\n",
        "DIR/MULTI.BIN": hashlib.shake_256(b"live").digest(65539),
        "GONE.TXT": b"Deleted small file.\n",
        "DELETED.BIN": hashlib.shake_256(b"deleted").digest(8193),
    }
    if fs.startswith("ext"):
        files["SPARSE.BIN"] = b"start" + bytes(65536) + b"end"
    with image.open("xb+") as stream:
        stream.truncate(SIZES_MIB[fs] << 20)
        if fs in EXFAT_CLUSTERS:
            cluster = EXFAT_CLUSTERS[fs]
            run(folder, "mkfs.exfat", "-c", str(cluster), image)
            populate_exfat(stream, cluster, files, DELETED)
            run(folder, "fsck.exfat", "-n", image)
        else:
            populate_from_source(folder, image, fs, files, helper)
    image.chmod(0o400)
    expected = {}
    for name, data in files.items():
        deleted = name in DELETED
        display = "_" + name[1:] if deleted and fs.startswith("fat") else name
        expected["/" + display] = ("/" + name, deleted, len(data), hashlib.sha256(data).hexdigest())
    return image, expected


def put(mapping, key, value):
    if key in mapping:
        raise ValueError(f"duplicate path {key}")
    mapping[key] = value


def testdisk(exe, folder, ntfs):
    listing, copies = {}, {}
    commands = [LIST, UNDELETE] if ntfs else [LIST]
    for command in commands:
        undelete = command == UNDELETE
        dest = folder / ("undelete" if undelete else "list")
        dest.mkdir()
        run(dest, exe, "/log", "/cmd", "../volume.img", command)
        log = (dest / "testdisk.log").read_text(encoding="utf-8")
        if ("TestDisk exited normally." not in log or "Syntax error" in log
                or ("NTFS undelete done" if undelete else "Copy done!") not in log):
            raise ValueError(f"Incomplete TestDisk run for {folder.name}: {log[-700:]}")
        # dir_aff_log emits X for deleted entries. NTFS allundelete uses
        # log_list_file, which prints ./name without that marker.
        for line in log.splitlines():
            match = re.fullmatch(
                r"([ X]) *\d+ ([-d])\S{9} +\d+ +\d+ +(\d+) .*? (\.?/.*)", line)
            if not match:
                if re.match(r"[ X] *\d+ [-d]\S{9} ", line):
                    raise ValueError(f"Unrecognized TestDisk entry {line!r}")
                continue
            flag, kind, size, path = match.groups()
            if path.endswith(("/.", "/..")):
                continue
            entry = (kind == "d", undelete or flag == "X", int(size))
            put(listing, path.removeprefix("."), entry)
        for path in dest.rglob("*"):
            if path.is_file() and path != dest / "testdisk.log":
                put(copies, "/" + path.relative_to(dest).as_posix(), digest(path))
    return listing, copies


def rescue(exe, folder):
    listing, copies = {}, {}
    for line in run(folder, exe, "fs-list", "--json", "volume.img").splitlines():
        row = json.loads(line)
        put(listing, row["path"], (row["directory"], row["deleted"], row["size"]))
    run(folder, exe, "fs-copy", "volume.img", "-o", "tree")
    report = json.loads(run(folder, exe, "verify", "--json", "tree"))
    tree = folder / "tree"
    for line in (tree / "manifest.jsonl").read_text(encoding="utf-8").splitlines():
        row = json.loads(line)
        output = (tree / row["output"]).resolve()
        if not output.is_relative_to(tree / "files"):
            raise ValueError("unexpected output location")
        actual = digest(output)
        if actual != row["sha256"]:
            raise ValueError(f"Rescue digest mismatch for {output}")
        put(copies, row["entry"]["path"], actual)
    if (not report["completed"] or report["failed"] or report["extra"]
            or report["checked"] != len(copies)):
        raise ValueError(f"Rescue verification failed: {report}")
    # Route the same script through the standalone binary. C treats
    # filecopy as recursive even when the listing selected only the root.
    scripted = {}
    request = LIST.removesuffix(",filecopy")
    for line in run(folder, exe, "--json", "/cmd", "volume.img", request).splitlines():
        row = json.loads(line)
        if "path" in row:
            put(scripted, row["path"], (row["directory"], row["deleted"], row["size"]))
    if listing != scripted:
        raise ValueError("scripted volume listing differs from fs-list")
    for command, name in [(LIST, "script-copy"), (UNDELETE, "script-deleted")]:
        run(folder, exe, "/d", name, "/cmd", "volume.img", command)
        result = json.loads(run(folder, exe, "--json", "verify", name))
        actual = {}
        location = folder / name
        for line in (location / "manifest.jsonl").read_text(encoding="utf-8").splitlines():
            row = json.loads(line)
            path = (location / row["output"]).resolve()
            if not path.is_relative_to(location / "files"):
                raise ValueError("unexpected command output location")
            put(actual, row["entry"]["path"], digest(path))
        expected = {p: h for p, h in copies.items() if command == LIST or listing[p][1]}
        if actual != expected or result["failed"] or result["checked"] != len(expected):
            raise ValueError("scripted filesystem export disagrees with verified tree")
    return listing, copies


def compare(fs, expected, reference, rust):
    c_list, c_copy = reference
    r_list, r_copy = rust
    directories = {"/DIR"}
    if fs.startswith("ext"):
        directories.add("/lost+found")
    paths = directories.union(expected, c_list, c_copy, r_list, r_copy)
    for path in sorted(paths):
        row = {"volume": fs, "path": path}
        if path in expected:
            original, deleted, size, sha = expected[path]
            row.update(original=original, deleted=deleted, bytes=size, sha256=sha)
        for tool, listing, copies in [("testdisk", c_list, c_copy), ("rescue", r_list, r_copy)]:
            if path in listing:
                directory, removed, length = listing[path]
                row[tool + "_kind"] = "dir" if directory else "file"
                row[tool + "_deleted"] = removed
                row[tool + "_bytes"] = length
            if path in copies:
                row[tool + "_sha256"] = copies[path]
            if path in expected:
                row[tool + "_listing_ok"] = listing.get(path) == (False, deleted, size)
                row[tool + "_export_ok"] = copies.get(path) == sha
        if path in expected:
            row["result"] = "match" if all(v for k, v in row.items() if k.endswith("_ok")) else "difference"
        elif path in directories:
            same = (c_list.get(path) == r_list.get(path)
                    and c_list.get(path, ())[:2] == (True, False)
                    and path not in c_copy and path not in r_copy)
            row["result"] = "directory" if same else "difference"
        elif (fs == "ntfs" and path in NTFS_SYSTEM
              and path not in c_copy and path not in r_copy):
            row["result"] = "system"
        else:
            row["result"] = "unexpected"
        yield row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="new directory for reports")
    parser.add_argument("--rescue", required=True, type=Path)
    parser.add_argument("--testdisk", type=Path, default=shutil.which("testdisk"))
    args = parser.parse_args()
    if not args.testdisk:
        parser.error("provide --testdisk or put TestDisk on PATH")
    c, rust = args.testdisk.resolve(strict=True), args.rescue.resolve(strict=True)
    for tool in (*FIXTURE_TOOLS, "cc"):
        if not shutil.which(tool):
            parser.error(f"{tool} is required")
    args.output.mkdir()
    rows = []
    with tempfile.TemporaryDirectory(dir=args.output.resolve()) as temp:
        base = Path(temp)
        os.environ.update(HOME=temp, LC_ALL="C.UTF-8", TERM="xterm", TZ="UTC", TMPDIR=temp)
        os.environ.pop("MTOOLSRC", None)
        version = run(base, c, "/version")
        if "ext2fs lib: none" in version or "ntfs lib: none" in version:
            parser.error("TestDisk needs both ext2fs and NTFS support")
        metadata = {
            "testdisk": version.splitlines(), "testdisk_sha256": digest(c),
            "rescue": run(base, rust, "--version").strip(), "rescue_sha256": digest(rust),
            "fixture_tools_sha256": {tool: digest(Path(shutil.which(tool))) for tool in FIXTURE_TOOLS},
            "verified_unchanged_images_sha256": {},
        }
        helper = base / "fixture-ntfs"
        run(base, "cc", Path(__file__).with_suffix(".c").resolve(), "-lntfs-3g", "-o", helper)
        for fs in SIZES_MIB:
            folder = base / fs
            folder.mkdir()
            image, expected = fixture(folder, fs, helper)
            before = digest(image)
            reference = testdisk(c, folder, fs == "ntfs")
            if digest(image) != before:
                raise ValueError(f"TestDisk changed {fs}")
            rust_results = rescue(rust, folder)
            if digest(image) != before:
                raise ValueError(f"Rescue changed {fs}")
            metadata["verified_unchanged_images_sha256"][fs] = before
            rows.extend(compare(fs, expected, reference, rust_results))
    with (args.output / "filesystems.csv").open("x", newline="", encoding="utf-8") as stream:
        fields = ["volume", "path", "original", "deleted", "bytes", "sha256"]
        for tool in ("testdisk", "rescue"):
            fields.extend(f"{tool}_{field}" for field in
                          ("kind", "deleted", "bytes", "sha256", "listing_ok", "export_ok"))
        fields.append("result")
        writer = csv.DictWriter(stream, fieldnames=fields, lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)
    metadata["filesystems_csv_sha256"] = digest(args.output / "filesystems.csv")
    (args.output / "filesystem-versions.json").write_text(json.dumps(metadata, indent=2) + "\n")
    for row in rows:
        if row["result"] in ("difference", "unexpected"):
            print(row)
    print(f"{sum(r['result'] == 'match' for r in rows)}/{sum('original' in r for r in rows)} "
          "file listings and exports match both tools and originals")
    return int(any(r["result"] in ("difference", "unexpected") for r in rows))


if __name__ == "__main__":
    raise SystemExit(main())
