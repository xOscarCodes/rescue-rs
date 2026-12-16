"""Create standalone downloads using the exact tested binaries from each kit."""
from copy import copy
import hashlib
from pathlib import Path
import tarfile
import zipfile


def split(source: Path, output: Path, version: str, signing: str):
    prefix = f"Rescue-{version}/"
    output.mkdir(exist_ok=True, parents=True)
    assets = []

    def save(name, data):
        path = output / name
        with path.open("xb") as f:
            f.write(data)
        path.chmod(0o755)
        assets.append(path)

    for program in ["rescue", "rescue-desktop"]:
        name = f"{program}-v{version}"
        with tarfile.open(source / f"rescue-v{version}-linux-x86_64.tar.gz") as archive:
            save(f"{name}-linux-x86_64", archive.extractfile(prefix + program).read())
        with zipfile.ZipFile(source / f"rescue-v{version}-windows-x86_64.zip") as archive:
            save(f"{name}-windows-x86_64.exe", archive.read(prefix + program + ".exe"))

    name = f"v{version}-macos-universal-{signing}"
    app = output / f"rescue-desktop-{name}.zip"
    with zipfile.ZipFile(source / f"rescue-{name}.zip") as archive:
        save(f"rescue-{name}", archive.read(prefix + "rescue"))
        with zipfile.ZipFile(app, "x") as dest:
            for entry in archive.infolist():
                if entry.filename.startswith(prefix + "Rescue.app/"):
                    data = archive.read(entry)
                    entry = copy(entry)
                    entry.filename = entry.filename[len(prefix):]
                    dest.writestr(entry, data)
        with zipfile.ZipFile(app) as check:
            binary = check.getinfo("Rescue.app/Contents/MacOS/Rescue")
            if not binary.external_attr >> 16 & 0o111 or check.testzip():
                raise ValueError("macOS bundle failed its integrity check")
            for item in check.namelist():
                if check.read(item) != archive.read(prefix + item):
                    raise ValueError(f"bundle mismatch for {item}")
    assets.append(app)
    return sorted(assets)


def checksums(paths):
    return "".join(f"{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.name}\n" for p in sorted(paths))
