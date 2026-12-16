"""Compare partition recovery on fresh, unmounted regular images on Linux."""
import argparse
import csv
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile
import uuid
import zlib

if __package__:
    from .compare_filesystems import digest, run
    from .fixture_exfat import populate_exfat
else:
    from compare_filesystems import digest, run
    from fixture_exfat import populate_exfat

SS = 512
MIB = 1 << 20
ARCH = {"mbr": "partition_i386", "gpt": "partition_gpt"}
TOOLS = ("mkfs.fat", "mcopy", "mke2fs", "debugfs", "mkntfs", "ntfscp",
         "mkfs.exfat", "fsck.exfat")
FILECOPY = "list,recursive,fullpathname,filecopy"
NONSTANDARD = {"short-array": "16384", "revision-2": "revision"}


@dataclass(frozen=True)
class Volume:
    fs: str
    start: int  # bytes
    size: int
    slot: int

    @property
    def payload(self):
        # Same filename, different bytes in every partition of a disk.
        return hashlib.shake_256(f"{self.fs}/{self.start}".encode()).digest(8193)


PRIMARY = Volume("FAT12", MIB, 2 * MIB, 1)
LOGICAL = Volume("FAT12", 5 * MIB, 2 * MIB, 5)
LAST = Volume("ext2", 9 * MIB, 8 * MIB, 6)
GPT_DATA = Volume("ext2", 5 * MIB, 8 * MIB, 2)


@dataclass(frozen=True)
class Case:
    scheme: str
    damage: str
    volumes: tuple[Volume, ...]
    record: int = 0  # absolute address of a surviving backup


def cases():
    for name in ("no-table", "missing-link", "missing-ebr-signature", "missing-logical"):
        yield Case("mbr", name, (PRIMARY, LOGICAL, LAST))
    for name in ("no-primary", "no-backup", "primary-header-crc", "backup-header-crc",
                 "primary-array-crc", "backup-array-crc", "both-header-crcs",
                 "no-table", "conflicting-copies"):
        yield Case("gpt", name, (PRIMARY, GPT_DATA))
    for name in NONSTANDARD:
        yield Case("gpt", name, (PRIMARY,))
    for fs, size, distance in (("FAT32", 64 * MIB, 6 * SS), ("exFAT", 32 * MIB, 12 * SS),
                               ("NTFS", 32 * MIB, 32 * MIB - SS),
                               ("ext4", 32 * MIB, 8193 * 1024)):
        for scheme in ARCH:
            yield Case(scheme, f"lost-{fs}", (Volume(fs, MIB, size, 1),), MIB + distance)
    # Keep an unrelated primary while replacing the missing second slot.
    yield Case("mbr", "second-NTFS", (PRIMARY, Volume("NTFS", 5 * MIB, 32 * MIB, 2)),
               37 * MIB - SS)


def format_volume(base, v):
    folder = base / f"{v.fs}-{v.start}"
    image = folder / "volume.img"
    if not image.exists():
        source = folder / "source"
        source.mkdir(parents=True)
        payload = source / "DATA.BIN"
        payload.write_bytes(v.payload)
        with image.open("xb+") as stream:
            stream.truncate(v.size)
            if v.fs.startswith("FAT"):
                run(folder, "mkfs.fat", "--invariant", "-F", v.fs[3:], "-h",
                    str(v.start // SS), image)
                run(folder, "mcopy", "-i", image, payload, "::DATA.BIN")
            elif v.fs.startswith("ext"):
                extra = ["-O", "metadata_csum", "-g", "8192"] if v.fs == "ext4" else []
                run(folder, "mke2fs", "-q", "-t", v.fs, "-b", "1024", *extra, "-d", source, image)
            elif v.fs == "NTFS":
                run(folder, "mkntfs", "-FQ", "-s", "512", "-c", "4096", "-p",
                    str(v.start // SS), "-H", "255", "-S", "63", image)
                run(folder, "ntfscp", image, payload, "/DATA.BIN")
            elif v.fs == "exFAT":
                run(folder, "mkfs.exfat", "-c", "4096", image)
                populate_exfat(stream, 4096, {"DATA.BIN": v.payload}, ())
                run(folder, "fsck.exfat", "-n", image)
                stream.seek(64)
                if stream.read(8) != bytes(8):
                    raise ValueError("exFAT fixture requires a zero stored partition offset")
        image.chmod(0o400)
    return image.read_bytes()


def dos_entry(disk, at, kind, start, size, relative=0, active=False):
    def chs(lba):
        track, sector = divmod(lba, 63)
        cyl, head = divmod(track, 255)
        return bytes([head, sector + 1, cyl])  # small fixtures
    first, count = start // SS, size // SS
    struct.pack_into("<B3sB3sII", disk, at, 128 if active else 0, chs(first), kind,
                     chs(first + count - 1), first - relative // SS, count)
    end = at // SS * SS + 510
    disk[end:end + 2] = b"\x55\xaa"


def mbr(disk, damage):
    # Old EBRs sit 1 MiB before their volumes. Rescue uses a new sector
    # immediately before each data extent. Neither may touch the data.
    a, b = LOGICAL.start - MIB, LAST.start - MIB
    end = LAST.start + LAST.size
    dos_entry(disk, 446, 1, PRIMARY.start, PRIMARY.size, active=True)
    dos_entry(disk, 462, 15, a, end - a)
    dos_entry(disk, a + 446, 1, LOGICAL.start, LOGICAL.size, a)
    dos_entry(disk, a + 462, 5, b, end - b, a)
    dos_entry(disk, b + 446, 0x83, LAST.start, LAST.size, b)
    if damage == "missing-link":
        disk[a + 462:a + 478] = bytes(16)
    elif damage == "missing-ebr-signature":
        disk[a + 510:a + 512] = bytes(2)
    elif damage == "missing-logical":
        disk[a + 446:a + 462] = bytes(16)


def gpt(disk, case):
    n = len(disk) // SS
    dos_entry(disk, 446, 0xee, SS, (n - 1) * SS)
    count = 1 if case.damage == "short-array" else 128
    revision = 0x20000 if case.damage == "revision-2" else 0x10000
    entries = bytearray(count * 128)
    for v in case.volumes:
        kind = ("0fc63daf-8483-4772-8e79-3d69d8477de4" if v.fs == "ext2"
                else "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7")
        struct.pack_into("<16s16sQQQ72s", entries, (v.slot - 1) * 128,
                         uuid.UUID(kind).bytes_le, uuid.UUID(int=v.slot).bytes_le,
                         v.start // SS, (v.start + v.size) // SS - 1,
                         1 << 60, f"Data {v.slot}".encode("utf-16le"))
    for at, other, table in ((1, n - 1, 2), (n - 1, 1, n - 33)):
        if at != 1:
            if case.damage in NONSTANDARD:
                break
            if case.damage == "conflicting-copies":
                entries[56] ^= 1  # Different name, still CRC-valid.
        disk[table * SS:table * SS + len(entries)] = entries
        pos = at * SS
        struct.pack_into("<8sIIIIQQQQ16sQIII", disk, pos, b"EFI PART", revision, 92, 0, 0,
                         at, other, 34, n - 34, uuid.UUID(int=3).bytes_le, table,
                         count, 128, zlib.crc32(entries))
        struct.pack_into("<I", disk, pos + 16, zlib.crc32(disk[pos:pos + 92]))
    pristine = hashlib.sha256(disk).hexdigest()
    for side, header, table in (("primary", SS, 2 * SS), ("backup", -SS, -33 * SS)):
        if case.damage == "no-" + side:
            start = SS if side == "primary" else len(disk) - 33 * SS
            disk[start:start + 33 * SS] = bytes(33 * SS)
        elif case.damage in (side + "-header-crc", "both-header-crcs"):
            disk[header + 16] ^= 1
        elif case.damage == side + "-array-crc":
            disk[table + 56] ^= 1
    return pristine


def fixture(base, path, case):
    last = case.volumes[-1]
    disk = bytearray(last.start + last.size + 3 * MIB)
    disk[440:446] = b"KEEPID"
    for v in case.volumes:
        disk[v.start:v.start + v.size] = format_volume(base, v)
    pristine = None
    if case.record:
        # Lost table entry and a lost filesystem primary.
        if case.damage == "second-NTFS":
            dos_entry(disk, 446, 1, PRIMARY.start, PRIMARY.size, active=True)
        begin = last.start + (1024 if last.fs == "ext4" else 0)
        size = {"ext4": 1024, "exFAT": 12 * SS}.get(last.fs, SS)
        disk[begin:begin + size] = bytes(size)
    elif case.damage != "no-table":
        if case.scheme == "mbr":
            mbr(disk, case.damage)
        else:
            pristine = gpt(disk, case)
    path.write_bytes(disk)
    path.chmod(0o400)
    return pristine


def listing(c, image):
    report = run(image.parent, c, "-lu", image.name)
    if "Sector size:512" not in report or "Size in sectors" not in report:
        raise ValueError(report)
    ranges = []
    for line in report.split("Size in sectors", 1)[1].splitlines():
        match = re.match(r"^\s*\d*\s*([*PLEX])\s+(.+?)\s+(\d+)\s+(\d+)\s+(\d+)\b", line)
        if not match:
            if re.match(r"^\s*\d+\s+[*PLEX]\s", line):
                raise ValueError(line)
            continue
        status, label, first, last, size = match.groups()
        if int(first) + int(size) - 1 != int(last):
            raise ValueError(line)
        if status not in "EX" and label != "EFI GPT":
            ranges.append((int(first) * SS, int(size) * SS))
    return sorted(ranges)


def scripted(c, image, dest, script):
    dest.mkdir()
    run(dest, c, "/debug", "/log", "/cmd", "../" + image.name, script)
    log = (dest / "testdisk.log").read_text()
    if "TestDisk exited normally." not in log:
        raise ValueError(log[-1000:])
    return log


def search(c, image, case):
    log = scripted(c, image, image.parent / "search", ARCH[case.scheme] + ",analyse,search")
    blocks = log.split("\nResults\n")[1:]
    if len(blocks) != 2 or "Syntax error" in log:
        raise ValueError(log[-1000:])
    results = []
    for block in blocks:
        # Linux godmode.c logs a sector-count/start pair per candidate.
        # Parse those numbers as data. Never execute text from a log.
        table, proposed = block.split("\ninterface_write()\n", 1)
        rows = re.findall(r'^echo "0 (\d+) linear \.\./disk\.img (\d+)" \| dmsetup create test\d+$',
                          table, re.M)
        if (table.strip() and not rows) or len(rows) != table.count("dmsetup create"):
            raise ValueError(table)
        results.append(sorted((int(start) * SS, int(size) * SS) for size, start in rows))
    proposed = proposed.split("\n\n", 1)[0]
    chosen = len(re.findall(r"^ *\d+ [*PL] ", proposed, re.M))
    if not chosen and "No partition found or selected" not in proposed:
        raise ValueError(proposed)
    return *results, chosen


def inspect(rust, image, deep=False):
    return json.loads(run(image.parent, rust, "--json", "inspect", image,
                          *(["--deep"] if deep else [])))


def intervals(layout):
    return sorted((p["offset"], p["size"]) for p in layout["partitions"])


def display(ranges):
    return " ".join(f"{start}+{length}" for start, length in ranges)


def refuse(rust, src, *args, contains=""):
    out = src.parent / "refused.img"
    result = subprocess.run([rust, args[0], src, *args[1:], "-o", out], cwd=src.parent,
                            stdin=subprocess.DEVNULL, capture_output=True, timeout=60)
    if (result.returncode != 1 or out.exists() or b"rescue:" not in result.stderr
            or contains not in result.stderr.decode()):
        raise ValueError(f"expected refusal for {args!r}, got {result}")


def verify_changes(src, dst, allowed):
    # Compare every byte outside the permitted half-open metadata intervals.
    size = src.stat().st_size
    if dst.stat().st_size != size:
        raise ValueError(f"size changed in {dst}")
    at = 0
    with src.open("rb") as original, dst.open("rb") as changed:
        for start, end in [*allowed, (size, size)]:
            if not at <= start <= end <= size:
                raise ValueError(allowed)
            while at < start:
                length = min(MIB, start - at)
                if original.read(length) != changed.read(length):
                    raise ValueError(f"unexpected change in bytes [{at}, {at + length})")
                at += length
            original.seek(end)
            changed.seek(end)
            at = end
    dst.chmod(0o400)


def check_tree(rust, dest, v):
    report = json.loads(run(dest.parent, rust, "--json", "verify", dest))
    if (report["failed"] or report["extra"] or not report["completed"]
            or report["checked"] != 1):
        raise ValueError(report)
    row = json.loads((dest / "manifest.jsonl").read_text())
    data = (dest / row["output"]).resolve()
    if (row["entry"]["path"] != "/DATA.BIN" or not data.is_relative_to(dest / "files")
            or digest(data) != row["sha256"] or data.read_bytes() != v.payload):
        raise ValueError(row)


def extract(image, v):
    volume = image.parent / f"slice-{v.slot}.img"
    with image.open("rb") as src:
        src.seek(v.start)
        volume.write_bytes(src.read(v.size))
    volume.chmod(0o400)
    return volume


def filecopies(c, rust, image, case):
    folder = image.parent
    for v in case.volumes:
        script = f"{ARCH[case.scheme]},advanced,{v.slot},{FILECOPY}"
        dest = folder / f"rust-{v.slot}"
        run(folder, rust, "/d", dest, "/cmd", image, script)
        check_tree(rust, dest, v)
        dest = folder / f"c-{v.slot}"
        log = scripted(c, image, dest, script)
        if v == LAST and "Support for this filesystem hasn't been implemented." in log:
            # TestDisk's slot 6 selected the preceding EBR link. Require
            # direct evidence of that selection, then check the exact slice.
            if (not re.search(r" X extended[^\n]*\nSupport for this filesystem", log)
                    or set(dest.iterdir()) != {dest / "testdisk.log"}):
                raise ValueError(log[-1000:])
            dest = folder / "c-slice"
            part = extract(image, v)
            before = digest(part)
            log = scripted(c, part, dest, "partition_none,advanced," + FILECOPY)
            if digest(part) != before:
                raise ValueError("TestDisk changed the extracted slice")
        files = sorted(p for p in dest.rglob("*") if p.is_file() and p != dest / "testdisk.log")
        if ("Syntax error" in log or "Copy done! 1 ok, 0 failed" not in log
                or files != [dest / "DATA.BIN"] or files[0].read_bytes() != v.payload):
            raise ValueError(log[-1000:])
    return "slot+slice" if (folder / "c-slice").exists() else "slot"


def rebuild_args(case):
    offsets = ",".join(str(v.start) for v in case.volumes)
    args = ["rebuild", "--scheme", case.scheme, "--volumes", offsets]
    if case.scheme == "mbr" and PRIMARY in case.volumes:
        args += ["--active", str(PRIMARY.start)]
    if LAST in case.volumes:
        args += ["--logical", f"{LOGICAL.start},{LAST.start}"]
    return args


def rebuild(rust, src, dst, case, record=0):
    args = rebuild_args(case)
    if record:
        args += ["--backup-record", str(record)]
    run(src.parent, rust, args[0], src, *args[1:], "-o", dst)
    n = src.stat().st_size
    if case.scheme == "gpt":
        allowed = [(446, 34 * SS), (n - 33 * SS, n)]
    else:
        allowed = [(446, SS)] + [(v.start - 66, v.start) for v in case.volumes if v.slot >= 5]
        with dst.open("rb") as image:
            image.seek(446)
            if image.read(1) != (b"\x80" if PRIMARY in case.volumes else b"\0"):
                raise ValueError("wrong active flag")
    verify_changes(src, dst, allowed)


def reject_conflicts(rust, src, case):
    v = case.volumes[-1]
    at = case.record
    refuse(rust, src, *rebuild_args(case), "--backup-record", str(at + SS))
    mutations = ["bad-checksum", "different-uuid"] if v.fs == "ext4" else ["different-serial"]
    if v.fs == "FAT32":
        mutations.append("competing-copy")
    for mutation in mutations:
        with tempfile.TemporaryDirectory(dir=src.parent) as tmp:
            image = Path(tmp) / "control.img"
            shutil.copyfile(src, image)
            with image.open("r+b") as f:
                f.seek(at)
                record = bytearray(f.read(1024 if v.fs == "ext4" else SS))
                if mutation == "bad-checksum":
                    record[1023] ^= 1
                    f.seek(at)
                elif mutation == "different-uuid":
                    record[:] = format_volume(src.parent.parent, v)[1024:2048]
                    record[104] ^= 1  # Keep ext magic, damage the primary UUID and checksum.
                    f.seek(v.start + 1024)
                elif mutation == "different-serial":
                    record[{"FAT32": 67, "NTFS": 72, "exFAT": 100}[v.fs]] ^= 1
                    record[510] = 0  # Broken primary signature, conflicting surviving ID.
                    f.seek(v.start)
                else:
                    struct.pack_into("<H", record, 50, 13)
                    f.seek(v.start + 13 * SS)
                f.write(record)
            image.chmod(0o400)
            before = digest(image)
            refuse(rust, image, *rebuild_args(case), "--backup-record", str(at))
            if v.fs != "ext4":
                refuse(rust, image, "fs-copy", "--offset", str(v.start), "--length",
                       str(v.size), "--use-backup")
            if digest(image) != before:
                raise ValueError(f"modified {mutation} control")
    return 1 + len(mutations)


def boot_recovery(rust, folder, src, dst, case, baseline, row):
    v = case.volumes[-1]
    if baseline:
        refuse(rust, src, *rebuild_args(case), contains="unrecognised volume at byte")
        row["operation"] = "rebuild refused"
        table = src
    else:
        row["refused_backup_probes"] = reject_conflicts(rust, src, case)
        rebuild(rust, src, dst, case, case.record)
        row["operation"] = "rebuild from backup"
        table = dst
    if v.fs == "ext4":
        # Neither CLI has been asked to repair ext metadata. Check the
        # surviving tree independently with read-only alternate-superblock I/O.
        part = extract(table, v)
        before = digest(part)
        run(folder, "debugfs", "-c", "-s", str((case.record - v.start) // 1024),
            "-b", "1024", "-R", "dump /DATA.BIN ext.bin", part)
        if digest(part) != before or (folder / "ext.bin").read_bytes() != v.payload:
            raise ValueError("ext4 alternate superblock file mismatch")
        row["independent_export"] = "debugfs"
        return None
    bounds = ["--offset", str(v.start), "--length", str(v.size)]
    before = digest(table)
    run(folder, rust, "fs-copy", table, "--use-backup", *bounds, "-o", "from-backup")
    check_tree(rust, folder / "from-backup", v)
    row["rescue_backup_exports"] = 1
    fixed = folder / "boot.img"
    run(folder, rust, "repair-boot", table, *bounds, "-o", fixed)
    length = 12 * SS if v.fs == "exFAT" else SS
    verify_changes(table, fixed, [(v.start, v.start + length)])
    with fixed.open("rb") as stream:
        stream.seek(v.start)
        if stream.read(v.size) != format_volume(folder.parent, v) or digest(table) != before:
            raise ValueError("boot repair did not reproduce the original volume")
    if baseline:
        row["operation"] += ", repair boot then rebuild"
        rebuild(rust, fixed, dst, case)
        return dst
    return fixed


def recover(c, rust, folder, case, pristine, baseline, row):
    src, dst = folder / "disk.img", folder / "new.img"
    if case.record:
        for_files = boot_recovery(rust, folder, src, dst, case, baseline, row)
        if baseline and for_files is None:
            return
    elif case.damage == "conflicting-copies" or case.damage in NONSTANDARD:
        if baseline and case.damage in NONSTANDARD:
            run(folder, rust, "repair-gpt", src, "-o", dst)
            dst.chmod(0o400)
            row["operation"] = "nonstandard donor copied"
            row["testdisk_after"] = display(listing(c, dst))
            row["rescue_after"] = display(intervals(inspect(rust, dst)))
            reference = "" if case.damage == "short-array" else row["expected"]
            if row["testdisk_after"] != reference or row["rescue_after"] != row["expected"]:
                raise ValueError(row)
        else:
            refuse(rust, src, "repair-gpt")
            row["operation"] = "repair refused"
        return
    elif case.scheme == "gpt" and case.damage not in ("no-table", "both-header-crcs"):
        run(folder, rust, "repair-gpt", src, "-o", dst)
        dst.chmod(0o400)
        if digest(dst) != pristine:
            raise ValueError("repair differs from undamaged disk")
        row["operation"] = "repair exact"
        for_files = dst
    else:
        if case.scheme == "gpt":
            refuse(rust, src, "repair-gpt")
        rebuild(rust, src, dst, case)
        row["operation"] = "rebuild"
        for_files = dst

    # Verify the table itself, before any optional boot-sector repair.
    before = digest(dst)
    row["testdisk_after"] = display(listing(c, dst))
    layout = inspect(rust, dst, deep=bool(case.record))
    row["rescue_after"] = display(intervals(layout))
    if (row["testdisk_after"] != row["expected"] or row["rescue_after"] != row["expected"]
            or layout["scheme"].lower() != case.scheme or layout["warnings"]
            or [(p.get("order"), p["filesystem"]) for p in layout["partitions"]]
            != [(v.slot, v.fs) for v in case.volumes]):
        raise ValueError((row, layout))
    if for_files:
        original = digest(for_files)
        row["testdisk_export_mode"] = filecopies(c, rust, for_files, case)
        row["paired_file_exports"] = len(case.volumes)
        if digest(for_files) != original:
            raise ValueError("partition export modified the disk")
    if digest(dst) != before:
        raise ValueError("inspection modified output image")


def compare(c, rust, folder, case, baseline):
    src = folder / "disk.img"
    pristine = fixture(folder.parent, src, case)
    before = digest(src)
    listed = listing(c, src)
    quick, deep, chosen = search(c, src, case)
    if digest(src) != before:
        raise ValueError("TestDisk modified fixture")
    current = inspect(rust, src)
    scan = inspect(rust, src, deep=True)
    scripted_scan = json.loads(run(folder, rust, "--json", "/cmd", src,
                                   ARCH[case.scheme] + ",analyse,search"))
    if scripted_scan["partitions"] != scan["partitions"]:
        raise ValueError("scripted analysis and inspect --deep disagree")
    expected = [(v.start, v.size) for v in case.volumes]
    if (intervals(scan) != expected or [p["filesystem"] for p in scan["partitions"]]
            != [v.fs for v in case.volumes]):
        raise ValueError((case, scan))
    if case.record and not re.search(rf"backup .* at byte {case.record}\b",
                                     scan["partitions"][-1]["source"]):
        raise ValueError(scan)
    if not baseline and case.damage in NONSTANDARD:
        if not any(NONSTANDARD[case.damage] in warning for warning in current["warnings"]):
            raise ValueError("missing nonstandard GPT warning")
    if case.damage == "conflicting-copies" and not current["warnings"]:
        raise ValueError("missing warning for conflicting GPT copies")
    payloads = " ".join(hashlib.sha256(v.payload).hexdigest() for v in case.volumes)
    row = dict(scheme=case.scheme, damage=case.damage, expected=display(expected),
               testdisk_before=display(listed), rescue_before=display(intervals(current)),
               testdisk_quick=display(quick), testdisk_deep=display(deep),
               testdisk_deep_selected=chosen, rescue_deep=display(intervals(scan)),
               backup_record=case.record or "", refused_backup_probes=0, operation="",
               testdisk_after="", rescue_after="",
               rescue_backup_exports=0, paired_file_exports=0, testdisk_export_mode="",
               independent_export="", expected_payload_sha256=payloads)
    recover(c, rust, folder, case, pristine, baseline, row)
    if digest(src) != before:
        raise ValueError("Rescue modified fixture")
    return row, before


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="new report directory")
    parser.add_argument("--rescue", required=True, type=Path)
    parser.add_argument("--testdisk", type=Path, default=shutil.which("testdisk"))
    parser.add_argument("--baseline", action="store_true", help="check v0.5.1 behavior")
    args = parser.parse_args()
    if not args.testdisk:
        parser.error("provide --testdisk or put TestDisk on PATH")
    c, rust = args.testdisk.resolve(strict=True), args.rescue.resolve(strict=True)
    for tool in TOOLS:
        if not shutil.which(tool):
            parser.error(f"{tool} is required")
    args.output.mkdir()
    rows = []
    with tempfile.TemporaryDirectory(dir=args.output.resolve()) as tmp:
        base = Path(tmp)
        os.environ.update(HOME=tmp, TMPDIR=tmp, LC_ALL="C.UTF-8", TERM="xterm", TZ="UTC")
        os.environ.pop("MTOOLSRC", None)
        version = run(base, c, "/version")
        if "ext2fs lib: none" in version or "ntfs lib: none" in version:
            parser.error("TestDisk must include ext2fs and NTFS-3G support")
        meta = {"testdisk": version.splitlines(), "testdisk_sha256": digest(c),
                "rescue": run(base, rust, "--version").strip(), "rescue_sha256": digest(rust),
                "baseline": args.baseline, "verified_unchanged_images_sha256": {}}
        for case in cases():
            name = case.scheme + "-" + case.damage
            with tempfile.TemporaryDirectory(dir=base) as work:
                try:
                    row, sha = compare(c, rust, Path(work), case, args.baseline)
                except Exception as e:
                    raise RuntimeError(f"comparison failed on {name}") from e
                rows.append(row)
                meta["verified_unchanged_images_sha256"][name] = sha
    report = args.output / "partition-recovery.csv"
    with report.open("x", newline="", encoding="utf-8") as stream:
        writer = csv.DictWriter(stream, fieldnames=list(rows[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)
    meta["csv_sha256"] = digest(report)
    (args.output / "versions.json").write_text(json.dumps(meta, indent=2) + "\n")
    print(f"{len(rows)} cases, {sum(r['paired_file_exports'] for r in rows)} paired file exports")


if __name__ == "__main__":
    main()
