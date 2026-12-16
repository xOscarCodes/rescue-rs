"""Turn the four tested GitHub Actions artifacts into portable Rescue kits.

Run in a clean checkout with Python 3.12. The final step signs the macOS
binaries separately, then packages them with ditto on a Mac.
"""
import gzip
import hashlib
import json
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tomllib
import zipfile

from executables import split, checksums

NATIVE = Path("native")
BUILD = Path("kits")
DIST = Path("dist")
VERSION = tomllib.loads(Path("Cargo.toml").read_text())["package"]["version"]
TAG = "v" + VERSION
ROOT = "Rescue-" + VERSION
REPO = "https://github.com/xOscarCodes/rescue-rs"


def check_versions(tag):
    desktop = tomllib.loads(Path("desktop/Cargo.toml").read_text())["package"]["version"]
    web = json.loads(Path("desktop/tauri.conf.json").read_text())["version"]
    if not (desktop == web == VERSION and tag == TAG):
        raise ValueError(f"version mismatch {tag} {VERSION} {desktop} {web}")


def paths(name):
    root = NATIVE / ("rescue-" + name)
    ext = ".exe" if name.startswith("Windows") else ""
    cli = root / "target/release" / ("rescue" + ext)
    app = root / "desktop/target/release" / ("rescue-desktop" + ext)
    for path in (cli, app, root / "ThirdParty/INDEX.txt"):
        if not path.is_file() or not path.stat().st_size:
            raise ValueError(f"missing artifact {path}")
    return cli, app


def extras(kit, arches, start):
    for name in ("LICENSE", "NOTICE", "README.md"):
        shutil.copyfile(name, kit / name)
    for arch in arches:
        dest = kit / "ThirdParty"
        if len(arches) > 1:
            dest /= arch
        shutil.copytree(NATIVE / ("rescue-" + arch) / "ThirdParty", dest)
    revision = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    (kit / "REVISION").write_text(revision + "\n")
    # Bundle the complete corresponding source from the exact tested commit.
    subprocess.run(["git", "archive", "--format=zip", "--prefix=Source/",
                    "--output", kit / "Source.zip", "HEAD"], check=True)
    shutil.copytree("docs", kit / "docs")
    sample = Path("examples/sample")
    dest = kit / "Sample"
    dest.mkdir()
    data = gzip.decompress((sample / "image.dd.gz").read_bytes())
    records = json.loads((sample / "expected.json").read_bytes())
    if len(data) != 16 << 20 or len(records) != 13:
        raise ValueError("unexpected sample image or index")
    for offset, ext, size, digest in records:
        if hashlib.sha256(data[offset:offset + size]).hexdigest() != digest:
            raise ValueError(f"sample mismatch for {ext}")
    (dest / "image.dd").write_bytes(data)
    for name in ("README.txt", "expected.json"):
        shutil.copyfile(sample / name, dest / name)
    (kit / "START-HERE.txt").write_text(f"""Rescue {VERSION}

{start}

First try Sample/image.dd in the desktop app or run the command below
from this directory. Use .\\rescue.exe in PowerShell instead of ./rescue.

    ./rescue scan Sample/image.dd

The sample contains 13 generated files. See docs/guide.md for recovery
and verification. Work on an image copy, preserve the original and write
recovered data to a separate drive. Treat recovered content as untrusted.

See LICENSE, NOTICE and ThirdParty for licensing. Source.zip contains
the corresponding source. Check the release notes for signing status.
{REPO}/releases/tag/{TAG}
""", encoding="utf8")


def assemble():
    check_versions(TAG)
    BUILD.mkdir()
    DIST.mkdir()
    for arch, slug, start in [
        ("Linux-X64", "linux-x86_64", "Open rescue-desktop on Ubuntu 24.04 or a compatible system.\nInstall GTK 3, WebKitGTK 4.1 and the Ayatana AppIndicator runtime."),
        ("Windows-X64", "windows-x86_64", "Open rescue-desktop.exe on 64-bit Windows with the WebView2 Runtime.\nKeep any included DLLs beside the executables. The build is unsigned."),
    ]:
        cli, app = paths(arch)
        kit = BUILD / slug / ROOT
        kit.mkdir(parents=True)
        for p in (cli, app):
            with p.open("rb") as f:
                b = f.read(64)
                if slug.startswith("linux"):
                    valid = b.startswith(b"\x7fELF\x02\x01") and b[18:20] == b"\x3e\x00"
                else:
                    f.seek(struct.unpack_from("<I", b, 60)[0])
                    valid = b.startswith(b"MZ") and f.read(6) == b"PE\0\0\x64\x86"
                if not valid:
                    raise ValueError(f"unexpected binary {p}")
            shutil.copyfile(p, kit / p.name)
            (kit / p.name).chmod(0o755)
        if slug.startswith("windows"):
            for dll in app.parent.glob("*.dll"):
                shutil.copyfile(dll, kit / dll.name)
        extras(kit, [arch], start)
        fmt = "gztar" if slug.startswith("linux") else "zip"
        shutil.make_archive(str(DIST / f"rescue-{TAG}-{slug}"), fmt, kit.parent, ROOT)
    mx, ma = "macOS-X64", "macOS-ARM64"
    xcli, xapp = paths(mx)
    acli, aapp = paths(ma)
    mac = BUILD / ROOT
    subprocess.run([sys.executable, "tools/macos_bundle.py", xcli, acli, xapp, aapp, mac], check=True)
    extras(mac, [mx, ma], "Open Rescue.app on an Intel or Apple silicon Mac with macOS 12 or later.\nIf your system blocks an unnotarized build, build from source instead.")


def finish(status, run):
    if status not in ("unnotarized", "notarized") or not run.isdigit():
        raise ValueError("invalid signing result or run")
    mac = DIST / f"rescue-{TAG}-macos-universal-{status}.zip"
    subprocess.run(["ditto", "-c", "-k", "--keepParent", BUILD / ROOT, mac], check=True)
    for entry in DIST.glob("*.zip"):
        with zipfile.ZipFile(entry) as z:
            if z.testzip() is not None:
                raise ValueError(f"invalid archive {entry}")
    assets = sorted(DIST.iterdir())
    if len(assets) != 3:
        raise ValueError("expected exactly three platform downloads")
    assets.extend(split(DIST, DIST, VERSION, status))
    (DIST / "SHA256SUMS").write_text(checksums(assets))
    status_line = ("The macOS app is signed with Developer ID and notarized by Apple."
                   if status == "notarized" else
                   "**The Mac kit is ad hoc signed and has no Apple notarization.** "
                   "Gatekeeper may prevent launch. Build from source if needed.")
    notes = Path("docs/release.md").read_text(encoding="utf8")
    notes += f"\n\n{status_line}\n\n[Native tests for this commit]({REPO}/actions/runs/{run})"
    notes += f" · [Recovery guide]({REPO}/blob/{TAG}/docs/guide.md)"
    notes += f" · [Format coverage]({REPO}/blob/{TAG}/docs/formats.md)\n"
    (DIST / "RELEASE.md").write_text(notes, encoding="utf8")


if __name__ == "__main__":
    if len(sys.argv) == 1:
        assemble()
    elif sys.argv[1] == "finish":
        finish(*sys.argv[2:])
    elif sys.argv[1] == "version":
        check_versions(sys.argv[2] if len(sys.argv) > 2 else TAG)
        print(VERSION)
    else:
        raise ValueError("expected version or finish")
