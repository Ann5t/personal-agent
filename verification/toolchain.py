"""Fetch only official releases, or verify the same archives offline."""

import hashlib
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tarfile
import zipfile

LEAN = "4.22.0"
TLC = "1.8.0"
JAR = "tla2tools.jar"
DIGESTS = {
    "lean-4.22.0-linux.tar.zst": "85097a4d659fe388193a5efb0c413b880e101f1290cc41d00eb60847b18f064e",
    "lean-4.22.0-windows.zip": "2aef895431517fc2f19e8633d2905f4d406746ac96d77f7e6bf84fca292f0efb",
    JAR: "9b36e67cd0e1200c7c9cb7cb33ee3b23ace9df55d15e90a9a939f04a5a771ea1",
}


def verify(path: Path) -> None:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    if digest.hexdigest() != DIGESTS[path.name]:
        raise ValueError(f"SHA-256 mismatch for {path.name}: {digest.hexdigest()}")


def obtain(root: Path, archives: Path | None, name: str) -> Path:
    if archives is not None:
        path = archives / name
    else:
        path = root / name
        repo, version = ("tlaplus/tlaplus", TLC) if name == JAR else ("leanprover/lean4", LEAN)
        url = f"https://github.com/{repo}/releases/download/v{version}/{name}"
        print(f"Fetching {name}", flush=True)
        subprocess.run([
            "curl", "--disable", "--fail", "--silent", "--show-error", "--location",
            "--proto", "=https", "--retry", "2", "--connect-timeout", "20",
            "--max-time", "600", "--output", str(path), url,
        ], check=True, timeout=900)
    verify(path)
    return path


def prepare(root: Path, archives: Path | None) -> Path:
    system = platform.system().lower()
    if system not in {"linux", "windows"} or platform.machine().lower() not in {"amd64", "x86_64"}:
        raise ValueError("Use an x86-64 Ubuntu or Windows runner.")
    jar = obtain(root, archives, JAR)
    if jar != root / JAR:
        shutil.copyfile(jar, root / JAR)
        verify(root / JAR)
    folder = f"lean-{LEAN}-{system}"
    tree = root / folder
    # Only the compiler, shared libraries and Init are needed.
    if system == "windows":
        archive = obtain(root, archives, folder + ".zip")
        with zipfile.ZipFile(archive) as z:
            for name in z.namelist():
                if name.startswith((folder + "/bin/", folder + "/lib/lean/Init")):
                    z.extract(name, root)
        return tree / "bin" / "lean.exe"

    archive = obtain(root, archives, folder + ".tar.zst")
    if sys.version_info >= (3, 14) and not shutil.which("zstd"):
        # Network mounts and WSL shared folders make the default 10 KiB reads expensive.
        with tarfile.open(archive, "r|zst", bufsize=1024 * 1024) as tar:
            for member in tar:
                if (member.name == folder + "/bin/lean" or
                        member.name.startswith(folder + "/lib/lean/Init") or
                        member.name.startswith(folder + "/lib/") and ".so" in member.name):
                    tar.extract(member, root, filter="data")
    else:
        subprocess.run([
            "tar", "--zstd", "-xf", str(archive), "-C", str(root), "--wildcards",
            folder + "/bin/lean", folder + "/lib/lean/Init*", folder + "/lib/*.so*",
        ], check=True, timeout=180)
    return tree / "bin" / "lean"
