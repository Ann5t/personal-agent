"""Build the notices and exact upstream sources for the Slint preview."""
from __future__ import annotations

import argparse
import hashlib
import os
from pathlib import Path
import re
import subprocess
import tomllib
from zipfile import ZipFile, ZIP_STORED

ROOT = Path(__file__).resolve().parents[2]
CLIENT = ROOT / "apps/slint"
EXTRA = ROOT / "tools/notices/preview"
CARGO = Path(os.getenv("CARGO_HOME", Path.home() / ".cargo")) / "registry"
VERSION = tomllib.loads((CLIENT / "Cargo.toml").read_text("utf8"))["package"]["version"]
FONT_HASH = "a3041811a78c361b1de50f953c805e0244951c21c5bd412f7232ef0d899af0da"
BUILD = [
    (CLIENT, "personal-agent-slint", t) for t in (
        "x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu", "aarch64-linux-android", "x86_64-linux-android"
    )
] + [(ROOT, "agent-chat-service", target) for target in ("x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc")]


def packages():
    keys = set()
    for directory, package, target in BUILD:
        cmd = ["cargo", "tree", "-p", package, "--locked", "--offline", "--edges", "normal,build",
               "--prefix", "none", "--format", "{p}", "--target", target]
        tree = subprocess.check_output(cmd, cwd=directory, encoding="utf8")
        keys.update((n, v) for n, v in re.findall(r"(?m)^(\S+) v(\S+)", tree) if n != package)
    return keys


def notices(dest):
    groups = {}
    lines = [
        "Personal Agent " + VERSION,
        "Slint clients (including APK) · GPL-3.0-only · see COPYING",
        "Original project code and standalone server · MIT · see LICENSE",
        "Source and build instructions · https://github.com/Ann5t/personal-agent/tree/v" + VERSION,
        "Noto Sans SC · SIL OFL 1.1 · https://github.com/google/fonts/tree/a85815a42757630ce188fdad368c2dfc444d4773/ofl/notosanssc",
        "KaTeX fonts · SIL OFL 1.1 · see notices below",
        "\nRust runtime and build dependencies across the preview targets\n",
    ]

    def include(label, path):
        body = path.read_text("utf-8-sig", errors="replace").strip()
        if not body or "\0" in body:
            raise ValueError(label)
        groups.setdefault(body, set()).add(label)

    for file in ("OFL.txt", "RaTeX.NOTICES", "KaTeX-fonts-NOTICE.txt", "SIL-OFL-1.1.txt"):
        include(file, EXTRA / file)

    crates = packages()
    for name, version in sorted(crates):
        label = f"{name} {version}"
        path = next((CARGO / "src").glob(f"index.crates.io-*/{name}-{version}"))
        meta = tomllib.loads((path / "Cargo.toml").read_text("utf8"))["package"]
        license_id = meta.get("license", meta.get("license-file"))
        if not license_id:
            raise ValueError("Missing license: " + label)
        if "LicenseRef-Slint" in license_id:
            license_id = "GPL-3.0-only"
        lines.append(f"{label}  |  {license_id}  |  https://crates.io/crates/{name}/{version}")
        files = [f for f in path.iterdir() if f.is_file() and re.match(
            r"(LICEN[SC]E|COPYING|NOTICE|AUTHORS|THIRD.PARTY|OFL)([.\-_]|$)", f.name, re.I)]
        files.extend(f for f in (path / "LICENSES").glob("*.txt") if f.is_file())
        if name.startswith("ratex-"):
            files.append(EXTRA / "RaTeX.LICENSE")
        elif name.startswith("lyon_"):
            files.append(EXTRA / "lyon.LICENSE")
        elif name in {"taffy", "clipboard-win"}:
            files.append(EXTRA / (name + ".LICENSE"))
        elif name == "jni-sys-macros":
            files.append(next((CARGO / "src").glob("index.crates.io-*/jni-sys-0.4.*/LICENSE-MIT")))
        if not any(f.name.lower().startswith(("licen", "copying", "gpl-", "mit.", "apache-"))
                   or f.suffix == ".LICENSE" for f in files):
            raise ValueError("License not found in " + label)
        for f in sorted(files):
            include(label + "  " + f.name, f)
    for text, refs in groups.items():
        lines.extend(["\n" + "=" * 60, *sorted(refs), "", text])
    dest.write_text("\n".join(lines) + "\n", encoding="utf8", newline="\n")
    print(len(crates), "Rust dependencies,", len(groups), "distinct notices")


def sources(dest, font):
    # Use only original crates whose content matches Cargo.lock. In particular do not
    # copy build caches, registry credentials, modified checkouts or local configuration.
    if hashlib.sha256(font.read_bytes()).hexdigest() != FONT_HASH:
        raise ValueError("Unexpected font")
    entries = tomllib.loads((CLIENT / "Cargo.lock").read_text("utf8"))["package"]
    with ZipFile(dest, "x", compression=ZIP_STORED, allowZip64=True) as bundle:
        for pkg in entries:
            if pkg["name"] == "personal-agent-slint":
                continue
            if pkg.get("source") != "registry+https://github.com/rust-lang/crates.io-index":
                raise ValueError("Supply source for " + pkg["name"])
            name = f"{pkg['name']}-{pkg['version']}.crate"
            data = next((CARGO / "cache").glob("index.crates.io-*/" + name)).read_bytes()
            if hashlib.sha256(data).hexdigest() != pkg["checksum"]:
                raise ValueError(name)
            bundle.writestr("crates/" + name, data)
        bundle.writestr("NotoSansSC.ttf", font.read_bytes())
        bundle.writestr("OFL.txt", (EXTRA / "OFL.txt").read_bytes())
        bundle.writestr("Cargo.lock", (CLIENT / "Cargo.lock").read_bytes())
        bundle.writestr("COPYING", (ROOT / "COPYING").read_bytes())
        bundle.writestr("README.txt", (
            f"Personal Agent {VERSION} · Slint client dependencies\n"
            f"Application source, Android host and build scripts\nhttps://github.com/Ann5t/personal-agent/tree/v{VERSION}\n"
            "Each .crate is the original gzipped source tarball. Verify with Cargo.lock, then use tar -xf to unpack.\n"
            "The Android and Linux builds use NotoSansSC.ttf from this archive. See OFL.txt.\n").encode())


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--notices", required=True, type=Path)
    parser.add_argument("--sources", type=Path)
    parser.add_argument("--font", type=Path)
    args = parser.parse_args()
    if bool(args.sources) != bool(args.font):
        parser.error("Use --font and --sources together.")
    notices(args.notices)
    if args.sources:
        sources(args.sources, args.font)
