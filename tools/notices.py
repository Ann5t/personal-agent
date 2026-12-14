"""Collect versions, sources and upstream license notices for a release build."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tomllib
import zipfile

repo = Path(__file__).resolve().parents[1]
client = repo / "apps/client"
parser = argparse.ArgumentParser()
parser.add_argument("--webview-sdk", type=Path, required=True)
parser.add_argument("--output", type=Path, required=True)
args = parser.parse_args()

references = [
    "NSIS 3.13 (Windows setup, zlib compression)  |  https://nsis.sourceforge.io/License",
    "CPython 3.15.3 (Windows setup)  |  PSF License and bundled notices in runtime/LICENSE.txt"
    "  |  https://www.python.org/downloads/release/python-3153/",
    "Microsoft MXC 1.2.0  |  https://github.com/microsoft/mxc/blob/v1.2.0/docs/telemetry.md",
]
texts: dict[str, list[str]] = {}
missing = []


def record(path: Path, name: str, license_id: str, source: str):
    references.append(f"{name}  |  {license_id}  |  {source}")
    found = False
    for file in sorted(path.iterdir()):
        if not re.match(r"(?:LICEN[SC]E|COPYING|NOTICE|AUTHORS|THIRD.PARTY)(?:[.\-_]|$)", file.name, re.I):
            continue
        if not file.is_file() or file.stat().st_size > 2_000_000:
            continue
        content = file.read_text("utf-8-sig", errors="replace").strip()
        if not content or "\0" in content:
            continue
        texts.setdefault(content, []).append(f"{name}  {file.name}")
        if re.match("licen|copying", file.name, re.I):
            found = True
    if not found:
        # A few crates publish just the member directory of their upstream workspace.
        # webview2-rs root license from wravery/webview2-rs at edc2caf886175ccaebe86078c9cfe1ae2a187328.
        upstream = (repo / "tools/notices/webview2-rs.LICENSE").read_text(encoding="utf-8").strip()
        if name.startswith("webview2-com"):
            texts.setdefault(upstream, []).append(name)
        elif name == "mxc-sdk 1.2.0":
            source_license = repo / "tools/notices/mxc-1.2.0.LICENSE"
            texts.setdefault(source_license.read_text("utf-8").strip(), []).append(name)
        elif name in {"tracelogging 1.2.4", "tracelogging_macros 1.2.3", "flatbuffers 25.12.19"}:
            # Root LICENSE from the exact upstream git revision named by each crate.
            key = "flatbuffers" if name.startswith("flatbuffers") else "tracelogging"
            source_license = repo / f"tools/notices/{key}.LICENSE"
            texts.setdefault(source_license.read_text("utf-8").strip(), []).append(name)
        elif name == "selectors 0.41.0":
            # Upstream lib.rs references the Mozilla license instead of
            # shipping a copy. The unmodified crate is available at this URL.
            references.append("selectors 0.41.0 source  |  https://crates.io/api/v1/crates/selectors/0.41.0/download")
            notice = repo / "tools/notices/MPL-2.0.LICENSE"
            texts.setdefault(notice.read_text("utf-8").strip(), []).append(name)
        elif name.startswith("jni-sys-macros "):
            license_text = next(cargo.glob("*/jni-sys-0.4.*/LICENSE-MIT")).read_text(encoding="utf-8").strip()
            texts.setdefault(license_text, []).append(name)
        elif name in {"monty-alloc 1.7.0", "monty-types 1.7.0", "monty-macros 1.7.0"}:
            # The parent package includes the same workspace's MIT license.
            license_text = (path.parent / "monty-1.7.0/LICENSE").read_text("utf-8").strip()
            texts.setdefault(license_text, []).append(name)
        elif name.startswith("ruff_") and name.endswith(" 0.0.21"):
            # astral-sh/ruff/LICENSE at 05cdc36a45a29e078c2af9358969d0f576408bef.
            notice = repo / "tools/notices/ruff.LICENSE"
            texts.setdefault(notice.read_text("utf-8").strip(), []).append(name)
        elif name.startswith("cesu8 "):
            copyright_line = (path / "src/lib.rs").read_text(encoding="utf-8").split(".  See")[0].removeprefix("// ")
            texts.setdefault(upstream.replace("Copyright (c) 2021 Bill Avery", copyright_line), []).append(name)
        else:
            missing.append(name)


def run(cmd, cwd=repo):
    return subprocess.check_output(cmd, cwd=cwd, encoding="utf-8", errors="replace")


cargo = Path(os.getenv("CARGO_HOME", Path.home() / ".cargo")) / "registry/src"
crates: set[tuple[str, str]] = set()
for target in ["x86_64-pc-windows-msvc", "aarch64-pc-windows-gnullvm",
               "x86_64-linux-android", "aarch64-linux-android",
               "x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl"]:
    extra = ["-p", "agent-mobile-runner"] if target.endswith("-android") else []
    tree = run(["cargo", "tree", "--locked", "-p", "agent-hub", *extra, "--edges", "normal,build",
                "--prefix", "none", "--format", "{p}", "--target", target])
    for row in tree.splitlines():
        m = re.match(r"^(\S+) v([^\s]+)", row)
        if m and not m[1].startswith("agent-"):
            crates.add((m[1], m[2]))
for name, version in sorted(crates):
    root = next(cargo.glob(f"*/{name}-{version}"))
    manifest = tomllib.loads((root / "Cargo.toml").read_text("utf-8"))["package"]
    record(root, f"{name} {version}", manifest.get("license", "see license file"),
           f"https://crates.io/crates/{name}/{version}")

packages = json.loads((client / "package-lock.json").read_text(encoding="utf-8"))["packages"]
for path, item in sorted(packages.items()):
    if not path or item.get("dev") or not (client / path).is_dir():
        continue
    manifest = json.loads((client / path / "package.json").read_text(encoding="utf-8"))
    name = manifest["name"]
    if name.startswith("@napi-rs/canvas"):
        continue  # optional Node renderer, never shipped to WebView
    record(client / path, f"{name} {item['version']}", item.get("license", "see license file"),
           f"https://www.npmjs.com/package/{name}/v/{item['version']}")
    if name == "pdfjs-dist":
        for part in ("cmaps", "standard_fonts", "wasm"):
            for notice in sorted((client / path / part).glob("LICENSE*")):
                text = notice.read_text(encoding="utf-8-sig").strip()
                texts.setdefault(text, []).append(f"pdfjs-dist {item['version']} {part}/{notice.name}")

sdk = args.webview_sdk
expected = "56c9f26bdd07916a2d1949fb58a5c7e434dfa1173577dca879206050c4e718db"
if hashlib.sha256(sdk.read_bytes()).hexdigest() != expected:
    raise ValueError("Unexpected Microsoft.Web.WebView2 1.0.3800.47 NuGet archive")
references.append("Microsoft.Web.WebView2 1.0.3800.47  |  https://www.nuget.org/packages/Microsoft.Web.WebView2/1.0.3800.47")
with zipfile.ZipFile(sdk) as archive:
    for notice in ["LICENSE.txt", "NOTICE.txt"]:
        texts[archive.read(notice).decode("utf-8-sig").strip()] = ["Microsoft.Web.WebView2 " + notice]
out = ["Personal Agent — third-party notices", "", *references, ""]
for license_text, labels in texts.items():
    out.extend(["=" * 72, *labels, "", license_text, ""])
args.output.write_text("\n".join(out), encoding="utf-8", newline="\n")
print(len(references), "package references,", len(texts), "distinct notices.")
if missing:
    print("No standalone license at package root:", ", ".join(missing))
