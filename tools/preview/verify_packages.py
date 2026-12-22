"""Verify the signed preview first, then exercise its installers in fresh profiles."""
from __future__ import annotations

import argparse
from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import sys
import tarfile
import tempfile
import tomllib
from zipfile import ZipFile

from check import ROOT, VERSION, PACKAGE, FONT_HASH, check_extension, local_server
from package import CLIP_FILES, SERVICE
from windows import HOST_FILES

LEGAL = ("LICENSE", "COPYING", "THIRD-PARTY.txt")
ANDROID_CERT_SHA256 = "14bb66e256103da24ef45329e6502acfa2cabf3857b031703ec8eba2cbe3bacf"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def run(*args, **kwargs):
    result = subprocess.run(args, timeout=90, check=True, text=True, capture_output=True, **kwargs)
    return result.stdout.strip()


def legal(path, release):
    for name in LEGAL:
        require((path / name).read_bytes() == (release / name).read_bytes(), "Incorrect notice " + name)


def check_sources(path, version):
    # Verify the Cargo.lock shipped with this exact version, including target-specific crates.
    with ZipFile(path) as src:
        lock = tomllib.loads(src.read("Cargo.lock").decode())
        entries = {"Cargo.lock", "OFL.txt", "COPYING", "README.txt", "NotoSansSC.ttf"}
        for pkg in lock["package"]:
            if "source" not in pkg:
                require(pkg["name"] == "personal-agent-slint" and pkg["version"] == version, "Unexpected local crate")
                continue
            name = "crates/" + pkg["name"] + "-" + pkg["version"] + ".crate"
            entries.add(name)
            require(hashlib.sha256(src.read(name)).hexdigest() == pkg["checksum"], "Crate mismatch " + name)
        require(sorted(entries) == sorted(src.namelist()), "Unexpected source archive layout")
        require(hashlib.sha256(src.read("NotoSansSC.ttf")).hexdigest() == FONT_HASH, "Incorrect font")


def check_android_signer(output):
    # Build Tools 37 labels the signer by scheme instead of ordinal.
    # Count every certificate line before accepting a known label.
    lines = [line.strip() for line in output.splitlines()]
    counts = [line for line in lines if line.startswith("Number of signers:")]
    certs = [line for line in lines if "certificate SHA-256 digest:" in line]
    require(counts == ["Number of signers: 1"], "Expected exactly one Android signer")
    require(len(certs) == 1, "Expected exactly one Android signing certificate")
    label, _, digest = certs[0].partition(" certificate SHA-256 digest: ")
    require(label in ("Signer #1", "V3.0 Signer:"), "Unrecognized apksigner certificate format")
    require(digest == ANDROID_CERT_SHA256, "Unexpected Android signer")


def android(path, version, *, arm64_only=False):
    sdk = Path(os.environ["ANDROID_HOME"]) / "build-tools"
    builds = [p for p in sdk.iterdir() if re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", p.name)]
    tools = max(builds, key=lambda p: tuple(map(int, p.name.split("."))))
    exe = ".exe" if os.name == "nt" else ""
    signer = tools / ("apksigner.bat" if os.name == "nt" else "apksigner")
    output = run(signer, "verify", "--verbose", "--print-certs", path.name, cwd=path.parent)
    check_android_signer(output)
    info = run(tools / ("aapt" + exe), "dump", "badging", path.name, cwd=path.parent)
    match = re.search(r"^package: name='([^']+)' versionCode='([0-9]+)' versionName='([^']+)'", info, re.M)
    require(match and match[1] == PACKAGE and match[3] == version and int(match[2]) > 42, "Wrong Android package")
    require("application-debuggable" not in info and "launchable-activity:" in info, "Wrong Android build")
    for permission in ("CAMERA", "POST_NOTIFICATIONS"):
        require(f"uses-permission: name='android.permission.{permission}'" in info, f"Missing {permission} permission")
    for feature in ("android.hardware.camera", "android.hardware.camera.autofocus"):
        require(f"uses-feature-not-required: name='{feature}'" in info, f"Expected optional {feature}")
    require("uses-feature: name='android.hardware.camera" not in info, "APK requires camera hardware")
    run(tools / ("zipalign" + exe), "-c", "-P", "16", "4", path.name, cwd=path.parent)
    with ZipFile(path) as apk:
        expected = ["lib/arm64-v8a/libreading.so"]
        if not arm64_only:
            expected.append("lib/x86_64/libreading.so")
        require(sorted(name for name in apk.namelist() if name.endswith(".so")) == expected,
                "Wrong APK native libraries")
        for name in LEGAL:
            require(apk.read("assets/" + name) == (path.parent / name).read_bytes(), "APK notice mismatch")
    print("Android signer, package, alignment, permissions, architectures and notices verified", flush=True)


def windows(path, work, version):
    extracted = work / "windows"
    app = "PersonalAgent.exe"
    with ZipFile(path) as bundle:
        require(sorted(bundle.namelist()) == sorted("windows/" + name for name in (
            *LEGAL, app, "README.txt", "preview-version", "install-chat.ps1")), "Wrong Windows package")
        bundle.extractall(work)
    legal(extracted, path.parent)
    dest = work / "preview 安装"
    cmd = ["pwsh", "-NoProfile", "-NonInteractive", "-File", extracted / "install-chat.ps1",
           "-Destination", dest, "-NoShortcut"]
    expected = (extracted / app).read_bytes()
    # Use a harmless different file as the prior payload. Never execute it.
    (extracted / app).write_bytes(b"previous")
    run(*cmd)
    (extracted / app).write_bytes(expected)
    run(*cmd)
    run(*cmd)
    legal(dest, path.parent)
    require((dest / app).read_bytes() == expected and run(dest / app, "--version") == version, "Wrong Windows binary")
    require(not (dest / "PersonalAgent.previous.exe").exists(), "Installer kept a previous binary")
    (dest / "keep.txt").write_text("keep")
    run(*cmd, "-Uninstall")
    require(list(dest.iterdir()) == [dest / "keep.txt"], "Uninstall changed unrelated files")
    print("Windows install, replacement, version and uninstall verified")


def windows_setup(path, client_zip, work, version):
    """Exercise the full per-user installer without writing Start Menu or HKCU."""
    dest = (work / "主服务 安装").resolve()
    dest.mkdir()
    app = dest / "app"
    host = app / "host"

    def silent(exe, last, expected=0):
        # NSIS requires its final path argument to be unquoted (including spaces).
        # Quoting /D as a normal argv element silently changes its meaning.
        command = subprocess.list2cmdline([str(exe), "/S"]) + " " + last
        result = subprocess.run(command, timeout=100, capture_output=True, creationflags=subprocess.CREATE_NO_WINDOW)
        require(result.returncode == expected, f"Unexpected installer exit {result.returncode} (expected {expected})")

    install = "/D=" + str(dest)
    uninstall = "_?=" + str(app)
    silent(path, '"/D=incorrect path" ' + install, 10)
    app.mkdir()
    (app / "foreign").write_bytes(b"keep")
    silent(path, install, 12)
    require((app / "foreign").read_bytes() == b"keep", "Installer changed an unrelated folder")
    app.rename(dest / "other installation")
    silent(path, install)
    require("Integrated=0" in (app / "install.ini").read_text("ascii"), "Installer escaped the test folder")
    with (app / "PersonalAgent.exe").open("rb"):
        silent(path, install, 13)
        silent(app / "uninstall.exe", uninstall, 13)
    silent(path, install)
    require(not (dest / "previous").exists() and not (dest / "incoming").exists(), "Incomplete Windows repair")
    legal(app, path.parent)
    with ZipFile(client_zip) as z:
        require((app / "PersonalAgent.exe").read_bytes() == z.read("windows/PersonalAgent.exe"), "Wrong desktop")
    require(run(app / "PersonalAgent.exe", "--version") == version, "Wrong Windows desktop version")
    require(run(host / "agent-chat-service.exe", "--version") == version, "Wrong Windows host version")
    require(sorted(p.name for p in host.iterdir()) == sorted([*HOST_FILES, "agent-chat-service.exe"]),
            "Unexpected Windows host files")
    for name in HOST_FILES:
        expected = (ROOT / "tools" / name).read_bytes().replace(b"\r\n", b"\n")
        require((host / name).read_bytes().replace(b"\r\n", b"\n") == expected, f"Wrong Windows helper {name}")
    (app / "personal.txt").write_bytes(b"my file")
    (host / "personal.txt").write_bytes(b"my other file")
    silent(app / "uninstall.exe", uninstall)
    require((app / "personal.txt").read_bytes() == b"my file" and
            (host / "personal.txt").read_bytes() == b"my other file", "Removed unrelated files")
    require(sorted(p.name for p in app.iterdir()) == ["host", "personal.txt", "uninstall.exe"] and
            [p.name for p in host.iterdir()] == ["personal.txt"], "Windows uninstall incomplete")
    print("Windows setup, isolated destination, repair, busy and unrelated files verified")


def check_glibc(versions, minor):
    # Includes weak references. The dynamic loader still checks version needs at startup.
    needed = re.findall(r"\bName:\s+GLIBC_(\S+)", versions)
    require(needed, "No glibc version needs found")
    for version in needed:
        require(re.fullmatch(r"\d+\.\d+(?:\.\d+)?", version)
                and tuple(map(int, version.split("."))) <= (2, minor, 0),
                f"GLIBC_{version} is outside the documented glibc 2.{minor} baseline")


def linux(path, work, version, env):
    data = Path(env["XDG_DATA_HOME"])
    name = "io.github.ann5t.personalagent.chat.v" + version.replace(".", "_").replace("-", "_")
    dest = data / name
    binary = dest / "personal-agent-slint"
    menu = data / "applications" / (name + ".desktop")
    run("sh", path, "--extract", work / "desktop", env=env)
    source = work / "desktop/linux"
    legal(source, path.parent)
    host = source / "host"
    require((host / "agent-chat-service").is_file(), "No bundled Linux host")
    legal(host, path.parent)
    require(hashlib.sha256((host / "NotoSansSC.ttf").read_bytes()).hexdigest() == FONT_HASH,
            "Bundled Linux host font was not recovered")
    require(run(host / "agent-chat-service", "--version", env=env) == version, "Wrong bundled host version")
    run("sh", path, "--client", env=env)
    require(binary.is_file() and not (dest / "host").exists() and not Path(env["PA_SERVER_HOME"]).exists(),
            "Client-only installer created a host or a workspace")
    run("sh", path, "--uninstall", env=env)
    payload = source / binary.name
    check_glibc(run("readelf", "--version-info", payload, env={**env, "LC_ALL": "C"}), 35)
    expected = payload.read_bytes()
    payload.write_bytes(b"previous")
    run("sh", source / "install-chat.sh", env=env)
    for _ in range(2):
        run("sh", path, env=env, stdin=subprocess.DEVNULL)
    for item in [*SERVICE, *LEGAL, "agent-chat-service"]:
        require((dest / "host" / item).read_bytes() == (host / item).read_bytes(), f"Bundled Linux host mismatch {item}")
    require(os.access(dest / "host/agent-chat-service", os.X_OK), "Bundled host is not executable")
    require(not Path(env["PA_SERVER_HOME"]).exists(), "Desktop install created a server")
    legal(dest / "preview-licenses", path.parent)
    require(binary.read_bytes() == expected and run(binary, "--version", env=env) == version, "Wrong Linux binary")
    require(menu.is_file(), "No Linux menu entry")
    require(not (dest / "previous").exists(), "Installer kept a previous binary")
    run("sh", path, "--uninstall", env=env)
    require(not menu.exists() and not binary.exists() and not (dest / "host").exists(), "Linux uninstall incomplete")
    print("Linux install, replacement, version and uninstall verified")


def server(path, work, version, env):
    package = work / "server"
    binary = "agent-chat-service"
    base = Path(env["PA_SERVER_HOME"])
    pa = base / "bin/pa"
    with tarfile.open(path, "r:gz") as archive:
        entries = ["server/" + name for name in (*LEGAL, "README.txt", binary, *SERVICE)]
        require(sorted(entries) == sorted(archive.getnames()) and all(f.isfile() for f in archive),
                "Unexpected server package")
        archive.extractall(work, filter="data")
    legal(package, path.parent)
    check_glibc(run("readelf", "--version-info", package / binary, env={**env, "LC_ALL": "C"}), 34)
    instructions = (package / "README.txt").read_text("utf-8")
    require("仅供同版恢复" in instructions and "空目录安装" in instructions and "数据库升级" not in instructions,
            "The package must describe a fresh start and same-build recovery")

    def call(*args):
        return run(*args, cwd=package, env=env)

    call("sh", "pa-server.sh", "install")
    require(call(pa, "version") == version and call(base / "bin" / binary, "--version") == version, "Wrong server version")
    legal(base / "bin", path.parent)
    for name in SERVICE:
        actual = base / "bin" / ("pa" if name == "pa-server.sh" else name)
        require(actual.read_bytes() == (package / name).read_bytes(), "Missing or stale helper " + name)

    sample = work / "example.json"
    sample.write_text('[{"id":"a","messages":[{"role":"user","content":"sample"}]}]', encoding="utf8")
    bundle = work / "records.pah"
    call(pa, "history", "pack", "--provider", "Test", "--account", "one", "--out", bundle, sample)
    call(pa, "history", "check", bundle, "--review", work / "review.txt")
    require("sample" in (work / "review.txt").read_text("utf8"), "Cannot review a generated history package")

    require(call(base / "bin" / binary, "--check-store", base / "data") == "store ok", "Cannot open store")
    # Even with an explicit path, a previously used home cannot be taken over.
    previous = work / "other release"
    (previous / "data").mkdir(parents=True)
    store = previous / "data/chat.sqlite3"
    with sqlite3.connect(store) as db:
        db.executescript("PRAGMA user_version=4; CREATE TABLE history(thing); INSERT INTO history VALUES(1);")
    before = store.read_bytes()
    old_env = dict(env, PA_SERVER_HOME=str(previous))
    for command in (["sh", "pa-server.sh", "install"], [base / "bin" / binary, "--check-store", store.parent],
                    [pa, "backup", work / "old backup"]):
        result = subprocess.run(command, cwd=package, env=old_env, capture_output=True, timeout=20)
        require(result.returncode and store.read_bytes() == before, "Opened or changed an incompatible store")
    require(not (previous / "bin").exists(), "Replaced an existing home")
    default_env = {k: v for k, v in env.items() if k != "PA_SERVER_HOME"}
    default = Path(env["HOME"]) / ".local/share/personal-agent"
    (default / "data").mkdir(parents=True)
    sentinel = default / "data/chat.sqlite3"
    sentinel.write_bytes(before)
    run("sh", "pa-server.sh", "install", env=default_env, cwd=package)
    require(run(default / version / "bin/pa", "version", env=default_env) == version
            and sentinel.read_bytes() == before and not list((default / version / "data").iterdir()),
            "Default install inherited old data")
    # Verify a populated restore using the packaged installer and a real new device.
    with closing(sqlite3.connect(base / "data/chat.sqlite3")) as db:
        db.executescript("""
        INSERT INTO projects VALUES(1,'Sample');
        INSERT INTO rooms(id,remote,title,project) VALUES(1,'qa','Demo',1);
        INSERT INTO turns(seq,room,prompt,reply,state) VALUES(1,1,'test','restored-reply','complete');
        INSERT INTO assets(id,project,room,turn,name,kind) VALUES
            (1,1,1,1,'sent.txt','text'), (2,1,1,NULL,'draft.txt','text');
        INSERT INTO parts(asset,data) SELECT id,cast(name AS blob) FROM assets;
        INSERT INTO devices VALUES('old-qa-device','desktop',0,0);
        INSERT INTO drafts_owner VALUES(2,'old-qa-device');
        INSERT INTO follows(project,allowed) VALUES(1,1);
        INSERT INTO waiting(room,body) VALUES(1,'do not send');
        """)
    backup = work / "offline backup"
    call(pa, "backup", backup)
    call(pa, "verify", backup)
    blocked = subprocess.run([base / "bin" / binary, "--check-store", backup],
                             capture_output=True, timeout=45, env=env)
    require(blocked.returncode != 0, "Can run directly from backup")
    call(pa, "verify", backup)
    restored = work / "restored"
    call(pa, "restore", backup, restored)
    blocked = subprocess.run([base / "bin" / binary, "--check-store", restored / "data"],
                             capture_output=True, timeout=45, env=env)
    require(blocked.returncode != 0 and b"review-restore" in blocked.stderr, "Recovery started before review")
    review = json.loads(call(pa, "review-restore", restored))
    require(review["current"] and review["schema"] == 5, "Recovery review incomplete")
    call(pa, "accept-restore", restored, review["code"])
    recovered_env = dict(env, PA_SERVER_HOME=str(restored))
    run("sh", "pa-server.sh", "install", env=recovered_env, cwd=package)
    status = json.loads(run(restored / "bin/pa", "doctor", env=recovered_env))
    require(status["schema"] == 5 and not status["restore_pending"] and status["turns"] == 1
            and status["assets"] == 1, "Wrong restored data")
    report = work / "method.jsonl"
    call(pa, "compare-method", base / "bin/notification-cases.json", report)
    require(len(call(pa, "compare-method", "--check", report)) == 64, "Comparison cannot be verified")
    restored_db = restored / "data/chat.sqlite3"
    with closing(sqlite3.connect(restored_db)) as db:
        require(not db.execute("select 1 from devices union all select 1 from follows where allowed").fetchone(),
                "Restore inherited a device or project grant")
    instance = work / "isolated"
    instance.mkdir()
    with local_server(restored / "bin" / binary, instance, restored=restored_db.parent):
        with closing(sqlite3.connect(restored_db)) as db:
            require(db.execute("select asset,data from parts").fetchall() == [(1,b"sent.txt")],
                    "Lost a sent attachment or carried over a draft")
            require(db.execute("select body from waiting").fetchall() == [("do not send",)]
                    and db.execute("select count(*) from turns").fetchone() == (1,), "Replayed a queued message")
    print("Server install, backup, reviewed restore, fresh pairing, history, attachment and queue verified")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("version")
    parser.add_argument("--staged", action="store_true")
    parser.add_argument("--android", action="store_true")
    args = parser.parse_args()
    folder = args.folder.resolve(strict=True)
    subprocess.run(["node", Path(__file__).with_name("verify.mjs"), folder, args.version,
                    *(["--staged"] if args.staged else [])], check=True)

    def asset(suffix):
        return folder / f"personal-agent-{args.version}-{suffix}"

    check_sources(asset("client-dependencies.zip"), args.version)
    require(args.version == VERSION, "Use the verifier from the matching release")
    with ZipFile(asset("browser-clip.zip")) as clip:
        require(sorted(clip.namelist()) == sorted([*CLIP_FILES, "LICENSE"]), "Browser package file list")
        require(not clip.testzip() and all(clip.read(name) for name in clip.namelist()), "Browser package contents")
        check_extension(clip.read("manifest.json"), args.version)
        for name in clip.namelist():
            path = ROOT / "LICENSE" if name == "LICENSE" else ROOT / "apps/browser-clip" / name
            require(clip.read(name).replace(b"\r\n", b"\n") == path.read_bytes().replace(b"\r\n", b"\n"),
                    f"Browser package differs from this checkout: {name}")
    print("Browser extension manifest, permissions and contents verified")
    if args.android:
        android(asset("android.apk"), args.version)
        android(asset("android-arm64.apk"), args.version, arm64_only=True)
    with ZipFile(asset("android.apk")) as universal, ZipFile(asset("android-arm64.apk")) as arm:
        for name in ("AndroidManifest.xml", "classes.dex", "resources.arsc", "lib/arm64-v8a/libreading.so"):
            require(universal.read(name) == arm.read(name), "Android variants disagree on " + name)
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        if os.name == "nt":
            windows(asset("windows-x64.zip"), work, args.version)
            windows_setup(asset("windows-x64-setup.exe"), asset("windows-x64.zip"), work, args.version)
        else:
            env = dict(HOME=tmp, TMPDIR=tmp, PATH="/usr/bin:/bin", LANG="C.UTF-8",
                       PA_SERVER_HOME=str(work / "service 安装"), XDG_DATA_HOME=str(work / "user data"))
            linux(asset("linux-x64.run"), work, args.version, env)
            server(asset("server-linux-x64.tar.gz"), work, args.version, env)


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as exc:
        if exc.stderr:
            print(exc.stderr[-1500:], file=sys.stderr)
        raise
