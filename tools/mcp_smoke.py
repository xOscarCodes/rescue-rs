"""Exercise the installed Rescue CLI through the official Python MCP client.

    python -m pip install 'mcp>=1.22,<2'
    python tools/mcp_smoke.py path/to/rescue
"""
import asyncio
import gzip
from pathlib import Path
import sys
import tempfile
from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client
from mcp.shared.exceptions import McpError


async def test(executable, source, out, write):
    args = ["mcp", "--source-root", str(source), "--output-root", str(out)]
    if write:
        args.append("--allow-writes")
    server = StdioServerParameters(command=executable, args=args)
    async with stdio_client(server) as channels, ClientSession(*channels) as c:
        info = await c.initialize()
        assert info.serverInfo.name == "rescue-rs"
        await c.send_ping()
        available = {t.name: t for t in (await c.list_tools()).tools}
        assert "rescue_mcp" not in available
        assert ("rescue_recover" in available) == write
        assert available["rescue_scan"].annotations.readOnlyHint
        assert available["rescue_scan"].inputSchema["required"] == ["image"]

        async def call(tool, expected=True, **kwargs):
            result = await c.call_tool("rescue_" + tool, kwargs)
            assert result.isError != expected, (tool, result.content)
            return result.structuredContent

        assert (await call("files"))["entries"][0]["name"] == "original.dd"
        assert (await call("formats", extended=True))["total_records"] == 347
        assert available["rescue_fidentify"].annotations.readOnlyHint
        await call("fidentify", expected=False, inputs=["original.dd", "../outside"])
        assert available["rescue_testdisk"].annotations.readOnlyHint
        assert ("rescue_testdisk_copy" in available) == write
        listing = await call("testdisk", image="original.dd", script="partition_none,analyse")
        assert listing["records"][0]["size"] == 16 << 20
        await call("testdisk", expected=False, image="original.dd", script="analyse,backup")
        select = "partition_none,fileopt,everything,disable,png,enable,search"
        scan = await call("scan", image="original.dd", photorec_cmd=select)
        assert scan["total_records"] == 1 and scan["records"][0]["extension"] == "png"
        session = source / "saved.ses"
        session.write_bytes(("#1\n../ignored path.img partition_none,255,blocksize,512,fileopt,everything,"
                             "disable,png,enable,options,paranoid,keep_corrupted_file_no,"
                             "wholespace,search,status=ext2_off,inter\n0-32767\n").encode() + bytes(40960))
        request = dict(image="original.dd", photorec_session=session.name, sector_size=512)
        resumed = await call("scan", **request)
        assert resumed["records"] == scan["records"]
        await call("scan", expected=False, image="original.dd", photorec_session="../outside")
        await call("scan", expected=False, **request, photorec_cmd=select)
        await call("scan", expected=False, image="../original.dd")
        await call("scan", expected=False, image="original.dd", output="ignored")
        if not write:
            try:
                await call("recover", expected=False, image="original.dd", output="rescued")
            except McpError as exc:
                assert exc.error.code == -32602
            else:
                raise AssertionError("disabled tool accepted")
            assert not list(out.iterdir())
        else:
            await call("recover", expected=False, image="original.dd", output="../outside")
            imported = await call("recover", **request, output="imported")
            assert imported["total_records"] == 1
            assert (await call("verify", dir="@output/imported"))["records"][0]["completed"]
            script = "partition_none,advanced,copy"
            await call("testdisk_copy", expected=False, image="original.dd", script=script,
                       output="slot.dd", max_output_bytes=7)
            assert not (out / "slot.dd").exists()
            copied = await call("testdisk_copy", image="original.dd", script=script, output="slot.dd")
            assert copied["summary"]["bytes"] == 16 << 20
            assert (out / "slot.dd").read_bytes() == (source / "original.dd").read_bytes()
            updates = []

            async def progress(n, total, message):
                updates.append(n)

            result = await c.call_tool("rescue_recover",
                                       {"image": "original.dd", "output": "rescued", "threads": 2},
                                       progress_callback=progress)
            assert not result.isError and result.structuredContent["summary"]["files"] == 13
            assert updates and updates[-1] == 16 << 20
            assert updates == sorted(set(updates))
            check = await call("verify", dir="@output/rescued")
            assert check["records"][0]["completed"]
            labels = await call("fidentify", inputs=["@output/rescued"], hints=["png", "jpg"], check=True)
            typed = [r["identification"] for r in labels["records"] if r["identification"]]
            assert sorted(t["extension"] for t in typed) == ["jpg", "png"]
            assert all(t["size"] == t["file_size"] for t in typed)
            await call("recover", expected=False, image="original.dd", output="rescued")
            report = await call("dfxml", dir="@output/rescued", output="report.xml")
            assert report["records"][0]["files"] == 13
            first = await call("recover", expected=False, image="original.dd", output="cut", max_files=3)
            assert first["status"] == "failed"
            second = await call("recover", image="original.dd", output="continued", continue_from="@output/cut")
            assert second["summary"]["files"] == 13
            assert (await call("verify", dir="@output/continued"))["records"][0]["completed"]
            mapped = await call("assemble", image="original.dd", output="joined.bin", raw=True,
                                map=[{"offset": "1048576", "size": 2}, {"offset": 0, "size": 1}])
            assert mapped["records"][0]["bytes"] == 3 and (out / "joined.bin").read_bytes() == b"BM\0"

        accepted = await call("scan", image="original.dd", background=True)
        for _ in range(250):
            page = await call("status", job_id=accepted["job_id"], limit=3)
            if page["status"] != "running":
                break
            await asyncio.sleep(0.02)
        assert page["status"] == "completed" and page["total_records"] == 13
        assert len(page["records"]) == 3 and page["next_offset"] == 3
        assert len((await call("status", offset=page["next_offset"]))["records"]) == 10
        print(info.protocolVersion, len(available), "tools,", "writes enabled" if write else "read only")


async def main():
    executable = str(Path(sys.argv[1]).resolve())
    with tempfile.TemporaryDirectory() as d:
        source, out = Path(d) / "inputs", Path(d) / "outputs"
        source.mkdir()
        out.mkdir()
        sample = Path(__file__).resolve().parents[1] / "examples" / "sample" / "image.dd.gz"
        data = gzip.decompress(sample.read_bytes())
        (source / "original.dd").write_bytes(data)
        for enabled in [False, True]:
            await test(executable, source, out, enabled)
        assert (source / "original.dd").read_bytes() == data


if __name__ == "__main__":
    asyncio.run(main())
