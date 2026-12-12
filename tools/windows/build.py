"""Build the two per-user NSIS installers from the already verified portable releases."""
from __future__ import annotations
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import re
import subprocess
import tempfile
import urllib.request
import zipfile

ROOT = Path(__file__).resolve().parents[2]
parser = argparse.ArgumentParser()
parser.add_argument("packages", type=Path, help="out/<version>")
parser.add_argument("--runtime", type=Path, help="verified python.org embeddable ZIPs")
args = parser.parse_args()
packages = args.packages.resolve()
version = packages.name
prefix = "personal-agent-" + version + "-windows-"
sums = packages / "SHA256SUMS.txt"
base = [line for line in sums.read_text().splitlines() if not line.endswith("-setup.exe")]


def checksum(path: Path):
    return f"{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.name}"


for line in base:
    name = line.split("  ", 1)[1]
    if Path(name).name != name or line != checksum(packages / name):
        raise ValueError("Unexpected asset " + name)
nsis = os.environ.get("MAKENSIS", "makensis")
flag = "/" if os.name == "nt" else "-"

# https://www.python.org/downloads/release/python-3153/
PYTHON = {
    "x64": ("amd64", "7a81e95e5d28752c0a22b3eb6511738ce22749c78d58785bcd41678477b1be50"),
    "arm64": ("arm64", "6f31ac98574250e30522ca0e09fce5b1489ac89857b84091c0ec7955afee87d2"),
}


def prepare_python(folder: Path, arch: str) -> None:
    cpu, expected = PYTHON[arch]
    archive_name = f"python-3.15.3-embed-{cpu}.zip"
    source = (args.runtime or folder) / archive_name
    if not source.exists() and not args.runtime:
        url = "https://www.python.org/ftp/python/3.15.3/" + archive_name
        with urllib.request.urlopen(url, timeout=120) as response:
            source.write_bytes(response.read(20 * 1024 * 1024))
    if hashlib.sha256(source.read_bytes()).hexdigest() != expected:
        raise ValueError(f"Incorrect hash for {archive_name}")
    target = folder / "runtime"
    target.mkdir()
    # Generate an exact uninstall list, so a user-added file is never removed.
    with zipfile.ZipFile(source) as archive:
        names = archive.namelist()
        if not {"LICENSE.txt", "python.exe", "python315.zip", "python315._pth"} <= set(names):
            raise ValueError("Incomplete Python runtime")
        for name in names:
            if not re.fullmatch(r"[a-zA-Z0-9_-][a-zA-Z0-9_.-]+", name):
                raise ValueError("Unexpected name in Python runtime")
            (target / name).write_bytes(archive.read(name))
    lines = ["!macro RemoveRuntime dir"]
    lines.extend('  Delete "${dir}\\runtime\\' + name + '"' for name in names)
    lines.extend(['  RMDir "${dir}\\runtime"', "!macroend"])
    (folder / "runtime.nsh").write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")


for arch in ("x64", "arm64"):
    with tempfile.TemporaryDirectory(prefix="pa-setup-") as temp:
        folder = Path(temp)
        prepare_python(folder, arch)
        shutil.copyfile(packages / "THIRD-PARTY.txt", folder / "THIRD-PARTY.txt")
        if arch == "x64":
            shutil.copyfile(packages / (prefix + arch + ".exe"), folder / "personal-agent.exe")
        else:
            with zipfile.ZipFile(packages / (prefix + arch + ".zip")) as archive:
                for name in ("personal-agent.exe", "WebView2Loader.dll"):
                    (folder / name).write_bytes(archive.read(name))
        target = packages / (prefix + arch + "-setup.exe")
        defines = {"VERSION": version, "ARCH": arch, "OUTPUT": target, "PAYLOAD": folder,
                   "MARK_ICON": ROOT / "apps/hub/mark.ico"}
        subprocess.run([nsis, flag+"V2", flag+"WX",
                        *[f"{flag}D{k}={v}" for k, v in defines.items()],
                        str(Path(__file__).with_name("setup.nsi").resolve())], check=True)
        if target.stat().st_size < 1_000_000 or target.read_bytes()[:2] != b"MZ":
            raise ValueError("Invalid installer")
        base.append(checksum(target))
        print(target.name, target.stat().st_size)
sums.write_text("\n".join(base) + "\n", encoding="utf-8", newline="\n")
