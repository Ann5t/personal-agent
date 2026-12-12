"""Build the two per-user NSIS installers from the already verified portable releases."""
from __future__ import annotations
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[2]
parser = argparse.ArgumentParser()
parser.add_argument("packages", type=Path, help="out/<version>")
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
for arch in ("x64", "arm64"):
    with tempfile.TemporaryDirectory(prefix="pa-setup-") as temp:
        folder = Path(temp)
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
