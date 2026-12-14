"""Package previously compiled release binaries without exposing private build artifacts."""
from __future__ import annotations

import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tarfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
VERSION = json.loads((ROOT / "apps/client/package.json").read_text(encoding="utf-8"))["version"]
parser = argparse.ArgumentParser()
parser.add_argument("--windows", type=Path, default=os.getenv("CARGO_TARGET_DIR", ROOT / "target"))
parser.add_argument("--arm-windows", type=Path, required=True)
parser.add_argument("--linux", type=Path, required=True)
parser.add_argument("--android", type=Path, required=True)
parser.add_argument("--output", type=Path, default=ROOT / "out" / VERSION)
parser.add_argument("--notices", type=Path)
args = parser.parse_args()
out = args.output
out.mkdir(parents=True, exist_ok=True)
name = "personal-agent-" + VERSION
assets = []
index = (ROOT / "apps/client/dist/index.html").read_bytes()
if b"/assets/index-" not in index or not __debug__:
    raise ValueError("Build the UI first, and run validation without python -O")


def check_paths(data: bytes, name: str) -> None:
    # Rust panic locations can retain developer directories even after stripping.
    # Check the native payloads before archiving, not only the outer APK or ZIP.
    for prefix in (b":\\Users\\", b":/Users/", b"/.cargo/registry/src/", b"\\.cargo\\registry\\src\\"):
        if prefix in data or prefix.decode("ascii").encode("utf-16le") in data:
            raise ValueError(f"{name} contains a build user path. Use the release build scripts.")


def check_ui(data: bytes, name: str) -> None:
    check_paths(data, name)
    if index not in data:
        raise ValueError(f"{name} was compiled with a different client bundle")
    if name not in ("arm64-v8a", "x86_64") and apk_payload not in data:
        raise ValueError(f"{name} must embed the signed APK from this release via PA_ANDROID_PACKAGE")


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def pe_check(path: Path, machine: int) -> None:
    data = path.read_bytes()
    if path.suffix.lower() == ".exe":
        check_ui(data, str(path))
    table = struct.unpack_from("<I", data, 0x3C)[0]
    assert data[table:table + 4] == b"PE\0\0" and struct.unpack_from("<H", data, table + 4)[0] == machine


def copy(source: Path, target: str) -> None:
    path = out / target
    shutil.copyfile(source, path)
    assets.append(path)


apk_payload = args.android.read_bytes()
with zipfile.ZipFile(args.android) as apk:
    for abi, machine in (("arm64-v8a", 183), ("x86_64", 62)):
        check_ui(apk.read(f"lib/{abi}/libagent_hub.so"), abi)
        runner = apk.read(f"lib/{abi}/libagent_mobile_runner.so")
        check_paths(runner, f"{abi} mobile runner")
        if runner[:6] != b"\x7fELF\x02\x01" or struct.unpack_from("<H", runner, 18)[0] != machine:
            raise ValueError(f"Unexpected mobile runner architecture in {abi}")
    assert "classes.dex" in apk.namelist()
copy(args.android, f"{name}-android.apk")

x64 = args.windows / "x86_64-pc-windows-msvc/release/personal-agent.exe"
pe_check(x64, 0x8664)
copy(x64, f"{name}-windows-x64.exe")
arm = args.arm_windows / "aarch64-pc-windows-gnullvm/release"
loaders = list((arm / "build").glob("webview2-com-sys*/**/out/arm64/WebView2Loader.dll"))
assert loaders and len({digest(item) for item in loaders}) == 1
loader = loaders[0]
pe_check(arm / "personal-agent.exe", 0xAA64)
pe_check(loader, 0xAA64)
package = out / f"{name}-windows-arm64.zip"
with zipfile.ZipFile(package, "w", compression=zipfile.ZIP_DEFLATED) as archive:
    archive.write(arm / "personal-agent.exe", "personal-agent.exe")
    archive.write(loader, loader.name)
    if args.notices:
        archive.write(args.notices, "THIRD-PARTY.txt")
assets.append(package)

for arch, relative, machine in [
    ("x64", "x86_64-unknown-linux-musl/release", 62),
    ("arm64", "aarch64-unknown-linux-musl/release", 183)
]:
    exe = args.linux / relative / "personal-agent"
    data = exe.read_bytes()
    check_ui(data, str(exe))
    head = data[:20]
    assert head[:4] == b"\x7fELF" and struct.unpack_from("<H", head, 18)[0] == machine
    package = out / f"{name}-linux-{arch}.tar.gz"
    with tarfile.open(package, "w:gz") as archive:
        contents = []
        for path, entry, mode in [(exe, "personal-agent", 0o755),
                                  (ROOT / "tools/linux/install.sh", "install.sh", 0o755),
                                  (ROOT / "apps/client/public/mark.svg", "mark.svg", 0o644),
                                  (args.notices, "THIRD-PARTY.txt", 0o644)]:
            if path:
                contents.append(f"{digest(path)}  {entry}\n")
                meta = archive.gettarinfo(str(path), entry)
                meta.mode, meta.uid, meta.gid = mode, 0, 0
                meta.uname = meta.gname = ""
                with path.open("rb") as stream:
                    archive.addfile(meta, stream)
        manifest = "".join(contents).encode()
        meta = tarfile.TarInfo("CONTENTS.sha256")
        meta.size, meta.mode = len(manifest), 0o644
        archive.addfile(meta, io.BytesIO(manifest))
    assets.append(package)
if os.getenv("PA_SIGNING_PATH"):
    subprocess.run(["node", str(ROOT / "tools/linux/package.mjs"), str(out)], check=True)
    assets.extend(out / f"{name}-linux-{arch}.run" for arch in ("x64", "arm64"))
if args.notices:
    copy(args.notices, "THIRD-PARTY.txt")
copy(ROOT / "LICENSE", "LICENSE")
sums = "".join(f"{digest(asset)}  {asset.name}\n" for asset in assets)
(out / "SHA256SUMS.txt").write_text(sums, encoding="utf-8", newline="\n")
for asset in assets:
    print(f"{asset.name:48} {asset.stat().st_size:10}")
