"""Assemble an unsigned universal Rescue app and CLI from four linked slices.

Arguments are the x86_64 CLI, arm64 CLI, x86_64 desktop, arm64 desktop
and a fresh destination directory. Run from the checkout root. Distribution
outside a development environment also requires code signing and notarization.
"""
from pathlib import Path
import plistlib
import struct
import sys
import tomllib


def universal(intel, arm, destination):
    slices = []
    blob = bytearray(48)
    struct.pack_into(">II", blob, 0, 0xcafebabe, 2)
    for index, path in enumerate((intel, arm)):
        data = path.read_bytes()
        magic, cpu, subtype, kind, count = struct.unpack_from("<5I", data)
        if magic != 0xfeedfacf or cpu != [0x01000007, 0x0100000c][index] or kind != 2:
            raise ValueError(f"unexpected Mach-O architecture for {path}")
        cmd = 32
        for _ in range(count):
            op, length = struct.unpack_from("<II", data, cmd)
            if length < 8 or length > len(data)-cmd:
                raise ValueError("bad load command size")
            if op in (0xc, 0x80000018, 0x8000001f):
                name = data[cmd + struct.unpack_from("<I", data, cmd+8)[0]:cmd+length].split(b"\0")[0]
                if not name.startswith((b"/usr/lib/", b"/System/Library/Frameworks/")):
                    raise ValueError(f"unexpected library {name!r}")
            cmd += length
        blob.extend(bytes(-len(blob) % (1 << 14)))
        offset = len(blob)
        struct.pack_into(">5I", blob, 8 + 20*index, cpu, subtype, offset, len(data), 14)
        blob.extend(data)
        slices.append((offset, data))
    destination.write_bytes(blob)
    destination.chmod(0o755)
    result = destination.read_bytes()
    assert all(result[offset:offset+len(data)] == data for offset, data in slices)


if __name__ == "__main__":
    xcli, acli, xdesk, adesk, output = map(Path, sys.argv[1:])
    output.mkdir()
    mac = output / "Rescue.app/Contents"
    (mac / "MacOS").mkdir(parents=True)
    (mac / "Resources").mkdir()
    universal(xcli, acli, output / "rescue")
    universal(xdesk, adesk, mac / "MacOS/Rescue")
    version = tomllib.loads(Path("desktop/Cargo.toml").read_text())["package"]["version"]
    info = dict(CFBundleName="Rescue", CFBundleExecutable="Rescue",
                CFBundleIdentifier="org.rescue-rs.desktop", CFBundlePackageType="APPL",
                CFBundleShortVersionString=version, CFBundleVersion=version,
                NSHighResolutionCapable=True, LSMinimumSystemVersion="12.0",
                CFBundleIconFile="Rescue.icns", CFBundleInfoDictionaryVersion="6.0")
    (mac / "Info.plist").write_bytes(plistlib.dumps(info))
    icon = Path("desktop/icons/icon.png").read_bytes()
    if struct.unpack_from(">II", icon, 16) != (256, 256):
        raise ValueError("expected a 256 pixel app icon")
    (mac / "Resources/Rescue.icns").write_bytes(
        struct.pack(">4sI4sI", b"icns", 16+len(icon), b"ic08", 8+len(icon)) + icon)
