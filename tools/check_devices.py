"""Smoke-test native disk metadata discovery without reading device contents.

Run only on a machine where listing storage devices is allowed. Never send
disk names, model strings or identifiers to CI logs.
"""
import json
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

binary = (Path(sys.argv[1]) if len(sys.argv) > 1 else
          Path("target/release/rescue" + (".exe" if sys.platform == "win32" else ""))).resolve()


def invoke(args, payload=b""):
    response = subprocess.run([str(binary), *args], input=payload, timeout=120,
                              capture_output=True)
    if response.returncode:
        # CLI error messages may include selected device identifiers.
        raise RuntimeError("native storage metadata query failed")
    return [json.loads(line) for line in response.stdout.splitlines()]


rows = invoke(["--json", "devices"])
assert len({row["path"] for row in rows}) == len(rows)
for row in rows:
    assert set(row) == {"path", "model", "size", "sector_size", "removable"}
    assert row["size"] > 0 and row["sector_size"] >= 512
    assert row["size"] % row["sector_size"] == 0
print(f"Discovery returned {len(rows)} whole disks with valid geometry.")
# Cloud machines may present no physical disks to the guest.
if rows:
    with tempfile.TemporaryDirectory() as root:
        frames = [
            {"method": "initialize", "id": 1, "params": {"protocolVersion": "2025-06-18"}},
            {"method": "notifications/initialized"},
            {"method": "tools/list", "id": 2},
            {"method": "tools/call", "id": 3,
             "params": {"name": "rescue_devices", "arguments": {}}},
        ]
        payload = "".join(json.dumps({"jsonrpc": "2.0", **frame}) + "\n" for frame in frames)
        with subprocess.Popen([str(binary), "mcp", "--source-root", root,
                               "--allow-device", rows[0]["path"]],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL) as server:
            timer = threading.Timer(120, server.kill)
            timer.start()
            try:
                server.stdin.write(payload.encode())
                server.stdin.flush()
                replies = [json.loads(server.stdout.readline()) for _ in range(3)]
                server.stdin.close()
                assert server.wait(timeout=10) == 0
            finally:
                timer.cancel()
                if server.poll() is None:
                    server.kill()
        tools = {tool["name"] for tool in replies[1]["result"]["tools"]}
        assert "rescue_devices" in tools and "rescue_acquire_disk" not in tools
        result = replies[2]["result"]["structuredContent"]
        assert result["records"] == [rows[0]]
        print("MCP listed only the granted disk without granting acquisition.")

