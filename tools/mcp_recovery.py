"""Check the MCP server against independent Linux disk tools on generated regular files.

See docs/mcp.md for prerequisites. The only input paths are the two executables.
"""
import argparse
import asyncio
from contextlib import asynccontextmanager
import gzip
import hashlib
import json
from pathlib import Path
import re
import struct
import subprocess
import tempfile

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client

SAMPLE = Path(__file__).resolve().parents[1] / "examples" / "sample"
MIB = 1 << 20


def run(*args, data=None):
    out = subprocess.run(args, input=b"" if data is None else data, capture_output=True, timeout=60)
    if out.returncode:
        raise RuntimeError(f"{args} exited with {out.returncode}: {out.stderr[-1000:]!r}")
    return out.stdout


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def blank(path, size):
    with path.open("xb") as stream:
        stream.truncate(size)


@asynccontextmanager
async def session(executable, writable):
    with tempfile.TemporaryDirectory() as directory:
        folder = Path(directory)
        src, out = folder / "input", folder / "output"
        src.mkdir()
        out.mkdir()
        args = ["mcp", "--source-root", str(src), "--output-root", str(out)]
        if writable:
            args.append("--allow-writes")
        params = StdioServerParameters(command=str(executable), args=args)
        async with stdio_client(params) as pipes, ClientSession(*pipes) as client:
            await client.initialize()
            tools = {tool.name for tool in (await client.list_tools()).tools}
            assert ("rescue_repair_gpt" in tools) == writable
            assert "rescue_acquire_disk" not in tools

            async def call(name, fail=False, **params):
                response = await client.call_tool("rescue_" + name, params)
                assert bool(response.isError) == fail, (name, str(response.content)[:500])
                value = response.structuredContent
                if not fail and name not in {"files", "cancel", "status"} and not params.get("background"):
                    assert value["status"] == "completed", (name, str(value)[:500])
                return value

            yield call, src, out
            await client.send_ping()


async def cancellation(executable):
    async with session(executable, False) as (call, src, out):
        image = src / "sparse.dd"
        blank(image, 4 << 30)
        image.chmod(0o400)
        before = image.stat()
        accepted = await call("scan", image=image.name, threads=1, background=True)
        assert accepted["status"] == "accepted"
        job = accepted["job_id"]
        assert (await call("status", job_id=job))["status"] == "running"
        await call("cancel", job_id=job + 1, fail=True)
        await call("cancel", job_id=job)
        async with asyncio.timeout(10):
            while True:
                status = (await call("status", job_id=job))["status"]
                if status == "cancelled":
                    break
                assert status in {"running", "cancelling"}, status
                await asyncio.sleep(0.05)
        assert (await call("files"))["entries"][0]["name"] == image.name
        now = image.stat()
        assert (now.st_size, now.st_mtime_ns) == (before.st_size, before.st_mtime_ns)
        assert not list(out.iterdir())
    print("Read-only 4 GiB scan cancelled. Session responded and wrote no output.")


def check_table(testdisk, image, expected):
    run("sfdisk", "--verify", image)
    table = json.loads(run("sfdisk", "--json", image))["partitiontable"]
    assert [(p["start"], p["size"]) for p in table["partitions"]] == expected
    listing = run(testdisk, "-lu", image).decode("utf-8")
    rows = re.findall(r"^\s*\d+\s+[PL*]\s+.+?\s+(\d+)\s+(\d+)\s+(\d+)\b",
                      listing.split("Size in sectors", 1)[1], re.M)
    assert [(int(start), int(length)) for start, _, length in rows] == expected
    assert all(int(end) - int(start) + 1 == int(length) for start, end, length in rows)


async def gpt(executable, testdisk):
    async with session(executable, True) as (call, src, out):
        original = src / "healthy.img"
        blank(original, 32 * MIB)
        expected = [(2048, 16384), (20480, 30720)]
        run("sfdisk", original, data=b'label: gpt\nstart=2048,size=16384,type=linux,name="Data"\n'
                                     b'start=20480,size=30720,type=uefi,name="EFI"\n')
        with original.open("r+b") as f:
            for start, length in expected:
                f.seek(512 * start)
                f.write(bytes(range(256)) * 2048)
                f.seek(512 * (start + length) - 7)
                f.write(b"TESTEND")
        check_table(testdisk, original, expected)
        healthy = sha(original)
        for case, locations in [("primary", [512]), ("backup", [-512]), ("array", [1025]),
                                ("backup-array", [-1024]), ("both", [512, -512])]:
            raw = bytearray(original.read_bytes())
            for pos in locations:
                raw[pos] ^= 0x10
            image = src / (case + ".img")
            image.write_bytes(raw)
            image.chmod(0o400)
            broken = sha(image)
            dest = out / image.name
            await call("repair_gpt", image=image.name, output=dest.name, fail=case == "both")
            if case == "both":
                assert not dest.exists()
            else:
                assert sha(dest) == healthy
                check_table(testdisk, dest, expected)
                result = await call("inspect", image="@output/" + dest.name)
                assert [(p["offset"], p["size"]) for p in result["records"]] == [
                    (512 * start, 512 * size) for start, size in expected]
                await call("repair_gpt", image=image.name, output=dest.name, fail=True)
                assert sha(dest) == healthy
            # Require the same authority, evidence and byte budget through
            # the TestDisk command adapter as through the dedicated tool.
            script = "partition_gpt,analyse,search,noconfirm,write"
            twin = out / ("script-" + image.name)
            request = dict(image=image.name, output=twin.name, script=script, max_files=1)
            await call("testdisk", image=image.name, script=script, fail=True)
            await call("testdisk_copy", **request, max_output_bytes=len(raw) - 1, fail=True)
            assert not twin.exists()
            written = await call("testdisk_copy", **request, max_output_bytes=len(raw), fail=case == "both")
            if case == "both":
                assert not twin.exists()
            else:
                assert written["summary"]["change"] == "write"
                assert written["summary"]["partitions"] == len(expected)
                assert written["summary"]["bytes"] == len(raw)
                assert sha(twin) == healthy
                check_table(testdisk, twin, expected)
                await call("testdisk_copy", **request, fail=True)
                assert sha(twin) == healthy
            assert sha(image) == broken and sha(original) == healthy
    print("Four GPT repairs matched through both MCP paths. TestDisk and sfdisk agreed. Both-header loss was refused.")


async def unformat(executable):
    async with session(executable, True) as (call, src, out):
        volume = src / "formatted.dd"
        blank(volume, 1440 * 1024)
        run("mkfs.fat", "-F", "12", volume)
        files = [("ONE", b"123456"), ("TWO", hashlib.shake_256(b"unformat").digest(42000))]
        for folder, _ in files:
            run("mmd", "-i", volume, "::/" + folder)
        for folder, data in files:
            path = src.parent / (folder + ".dat")
            path.write_bytes(data)
            run("mcopy", "-i", volume, path, "::/" + folder + "/")
        request = dict(image=volume.name, photorec_cmd="partition_none,wholespace,search,status=unformat")
        await call("scan", **request, fail=True)  # Directories are still allocated.
        run("mkfs.fat", "-F", "12", volume)
        volume.chmod(0o400)
        before = sha(volume)
        preview = await call("scan", **request)
        assert sorted(r["size"] for r in preview["records"]) == [6, 42000]
        assert all(r["integrity"] == "estimated" for r in preview["records"])
        assert not list(out.iterdir())
        dest = out / "orphaned"
        await call("recover", **request, output=dest.name, max_output_bytes=42005, fail=True)
        assert not dest.exists()
        saved = await call("recover", **request, output=dest.name, max_files=2, max_output_bytes=42006)
        assert saved["total_records"] == 2
        check = await call("verify", dir="@output/" + dest.name)
        assert check["records"][0]["completed"]
        assert sorted(p.read_bytes() for p in dest.glob("*.estimated.bin")) == sorted(b for _, b in files)
        assert sha(volume) == before
    print("FAT12 unformat restored 42,006 bytes and rejected live directories and an inadequate quota.")


async def fat(executable):
    async with session(executable, True) as (call, src, out):
        image = src / "case.img"
        size = 64 * MIB
        blank(image, size)
        run("mkfs.fat", "-F", "32", image)
        run("mmd", "-i", image, "::/CASE")
        inputs = gzip.decompress((SAMPLE / "image.dd.gz").read_bytes())
        expected = set()
        for i, (start, ext, length, digest) in enumerate(json.loads((SAMPLE / "expected.json").read_bytes())):
            path = src.parent / f"DATA{i:02d}.{ext[:3].upper()}"
            path.write_bytes(inputs[start:start+length])
            assert sha(path) == digest
            expected.add(digest)
            run("mcopy", "-i", image, path, "::/CASE/")
        deleted = src.parent / "GONE.DAT"
        deleted.write_bytes(hashlib.shake_256(b"deleted").digest(131120))
        run("mcopy", "-i", image, deleted, "::/")
        run("mdel", "-i", image, "::/GONE.DAT")
        healthy = sha(image)
        with image.open("r+b") as f:
            f.write(bytes(512))
        image.chmod(0o400)
        broken = sha(image)
        assert broken != healthy
        backup = dict(image=image.name, use_backup=True, length=size)
        entries = (await call("fs_list", **backup))["records"]
        (gone,) = [r for r in entries if r["deleted"]]
        assert gone["recoverable"] and gone["size"] == deleted.stat().st_size
        await call("fs_recover", **backup, id=gone["id"], output="gone.bin")
        assert sha(out / "gone.bin") == sha(deleted)
        await call("fs_copy", **backup, output="tree")
        digests = {sha(p) for p in (out / "tree" / "files").rglob("*") if p.is_file()}
        assert digests == expected | {sha(deleted)}
        verify = (await call("verify", dir="@output/tree"))["records"][0]
        assert verify["checked"] == len(digests) and verify["failed"] == 0
        await call("repair_boot", image=image.name, length=size, output="fixed.img")
        assert sha(out / "fixed.img") == healthy
        run("fsck.fat", "-n", out / "fixed.img")
        fixed = "@output/fixed.img"
        assert entries == (await call("fs_list", image=fixed))["records"]
        advanced = "partition_none,advanced,"
        await call("testdisk", image=image.name, script=advanced + "boot,backupfat", fail=True)
        request = dict(image=image.name, script=advanced + "boot,backupfat", output="scripted.img")
        await call("testdisk_copy", **request, max_output_bytes=size - 1, fail=True)
        assert not (out / "scripted.img").exists()
        result = await call("testdisk_copy", **request, max_output_bytes=size)
        assert result["summary"]["repair"] == "backupfat"
        assert sha(out / "scripted.img") == healthy
        await call("testdisk_copy", **request, fail=True)
        whole = src / "lost.img"
        with whole.open("xb") as f:
            f.seek(MIB)
            f.write(image.read_bytes())
            f.truncate(size + 2 * MIB)
        whole.chmod(0o400)
        before = sha(whole)
        backup_at = MIB + 6 * 512
        rebuild = dict(image=whole.name, scheme="gpt", volumes=[MIB], output="table.img")
        await call("rebuild", **rebuild, backup_record=[backup_at + 512], fail=True)
        assert not (out / "table.img").exists()
        await call("rebuild", **rebuild, backup_record=[backup_at])
        table = "@output/table.img"
        row, = (await call("inspect", image=table, deep=True))["records"]
        assert (row["offset"], row["size"], row["filesystem"]) == (MIB, size, "FAT32")
        volume = dict(image=table, offset=MIB, use_backup=True, length=size)
        reread = (await call("fs_list", **volume))["records"]
        relocated, = [r for r in reread if r["deleted"]]
        # FAT entry IDs are disk addresses. Never reuse the previous image's ID.
        assert relocated["id"] == gone["id"] + MIB
        await call("fs_recover", **volume, id=relocated["id"], output="table.bin")
        assert sha(out / "table.bin") == sha(deleted) and sha(whole) == before
        boot = (await call("testdisk", image=fixed, script=advanced + "boot"))["summary"]
        assert boot["identical"] and boot["backup"]["valid"] and boot["primary"]["valid"]
        listing = await call("testdisk", image=fixed, script=advanced + "list,recursive,fullpathname")
        assert {e["path"] for e in entries} == {e["path"] for e in listing["records"]}
        await call("testdisk_copy", image=fixed, script=advanced + "undelete,allundelete", output="only")
        (saved,) = [p for p in (out / "only" / "files").rglob("*") if p.is_file()]
        assert sha(saved) == sha(deleted)
        assert sha(image) == broken
    print("FAT32 backup browsing, tree export, undelete and whole-image repair matched the originals.")


async def external_log(executable):
    """Generate an external JBD2 log in regular files and replay a copy with e2fsck."""
    async with session(executable, True) as (call, src, out):
        disk, journal = src / "disk", src / "journal"
        journal_id = "8149f640-9a8c-46af-84f2-f0e1b03b2590"
        run("mke2fs", "-t", "ext4", "-q", "-F", "-O", "^has_journal", "-b", "1024",
            disk, "32M")
        run("mke2fs", "-q", "-F", "-O", "journal_dev", "-b", "1024", "-U",
            journal_id, journal, "16M")
        # A single registered user. No loop devices or mounted filesystems.
        with journal.open("r+b") as f:
            f.seek(2048 + 64)
            f.write(struct.pack(">I", 1))
            f.seek(2048 + 256)
            f.write(disk.read_bytes()[1128:1144])
        payload = src / "blocks"
        payload.write_bytes(b"A" * 1024 + b"B" * 1024)
        commands = [
            f"set_super_value journal_uuid {journal_id}", "set_super_value journal_dev 1",
            "feature has_journal", f"journal_open -c -v 3 -f {journal.name}",
            f"journal_write -b 7000,7001 {payload.name}",
            f"journal_write -b 7002 -r 7001 {payload.name}", "journal_close",
        ]
        subprocess.run(["debugfs", "-w", "-f", "-", disk.name], cwd=src, check=True,
                       input=("\n".join(commands) + "\n").encode(), capture_output=True, timeout=60)
        disk.chmod(0o400)
        journal.chmod(0o400)
        before = sha(disk), sha(journal)
        ref, ref_j = src.parent / "ref", src.parent / "ref.journal"
        ref.write_bytes(disk.read_bytes())
        ref_j.write_bytes(journal.read_bytes())
        run("e2fsck", "-y", "-E", "journal_only", "-j", ref_j, ref)
        request = dict(image=disk.name, output="result")
        for bad in [payload.name, "../ref.journal", str(ref_j)]:
            await call("replay_journal", **request, external_journal=bad, fail=True)
            assert not (out / "result").exists()
        size = disk.stat().st_size
        for length in [0, size - 512, size + 512]:
            await call("replay_journal", **request, external_journal=journal.name, length=length, fail=True)
            assert not (out / "result").exists()
        report, = (await call("replay_journal", **request, external_journal=journal.name, length=size))["records"]
        assert report["external_journal"] and report["filesystem"] == "ext"
        assert (report["transactions"], report["blocks"], report["revokes"]) == (2, 2, 1)
        ours, theirs = (out / "result").read_bytes(), ref.read_bytes()
        assert ours[:1024] == theirs[:1024] and ours[2048:] == theirs[2048:]
        assert ours[1120:1144] == theirs[1120:1144] and not (ours[1120] & 4)
        assert ours[7000*1024:7001*1024] == b"A" * 1024
        assert ours[7001*1024:7002*1024] == bytes(1024)
        assert ours[7002*1024:7003*1024] == b"A" * 1024
        await call("replay_journal", **request, external_journal=journal.name, fail=True)
        assert (sha(disk), sha(journal)) == before
    print("External journal replay matched e2fsck outside the separately checked primary superblock.")


async def ntfs(executable, sector, cluster):
    async with session(executable, True) as (call, src, out):
        original = src / "healthy.img"
        size = 32 * MIB
        blank(original, size)
        run("mkntfs", "-FQ", "-s", str(sector), "-c", str(cluster), original)
        marker = src.parent / "marker.bin"
        marker.write_bytes(hashlib.shake_256(b"ntfs").digest(253744))
        run("ntfscp", original, marker, "/marker.bin")
        healthy = original.read_bytes()
        primary, mirror = struct.unpack_from("<QQ", healthy, 48)
        for name, target in [("master", primary), ("mirror", mirror), ("boot", None)]:
            lost = bytearray(healthy)
            path = src / (name + ".img")
            dest = out / path.name
            if target is not None:
                first = target * cluster
                span = max(4096, cluster, 4 * sector)
                lost[first:first+span] = bytes(span)
                op, opts = "repair_mft", {}
            else:
                lost[:sector] = lost[-sector:] = bytes(sector)
                op, opts = "rebuild_ntfs", {"sector_size": sector}
            path.write_bytes(lost)
            path.chmod(0o400)
            await call(op, image=path.name, output=dest.name, length=size, **opts)
            restored = dest.read_bytes()
            if target is None:
                # Rebuilt headers recover filesystem geometry. Lost bootstrap bytes stay lost.
                assert restored[sector:-sector] == healthy[sector:-sector]
            else:
                assert restored == healthy
            assert run("ntfscat", dest, "/marker.bin") == marker.read_bytes()
            fixed = "@output/" + dest.name
            records = (await call("fs_list", image=fixed))["records"]
            (entry,) = [r for r in records if r["path"] == "/marker.bin"]
            saved = out / (name + ".bin")
            await call("fs_recover", image=fixed, id=entry["id"], output=saved.name)
            assert sha(saved) == sha(marker) and path.read_bytes() == lost
    print(f"NTFS {sector}/{cluster} metadata repairs passed. NTFS-3G and Rescue read the same payload.")


async def main():
    if not __debug__:
        raise RuntimeError("Run Python without -O to enable the comparison checks")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rescue", type=Path)
    parser.add_argument("--testdisk", required=True, type=Path)
    args = parser.parse_args()
    exe = args.rescue.resolve(strict=True)
    await cancellation(exe)
    await gpt(exe, args.testdisk.resolve(strict=True))
    await unformat(exe)
    await fat(exe)
    await external_log(exe)
    for sector, cluster in [(512, 4096), (4096, 4096), (512, 65536)]:
        await ntfs(exe, sector, cluster)


if __name__ == "__main__":
    asyncio.run(main())
