"""Stage only allowlisted release files. Signing is a separate, local step."""
from __future__ import annotations

import argparse
import hashlib
import io
import re
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
from zipfile import ZipFile, ZIP_DEFLATED

import windows
from check import ROOT, CLIENT, VERSION, FONT_HASH, check_versions

TOOLS = ROOT / "tools"
CLIP_FILES = ("manifest.json", "review.css", "review.html", "review.js", "excerpt.js")
SERVICE = (
    "bench_job.py", "window_job.py", "window_host.py", "window_cdp.py", "window_web.py", "NotoSansSC.ttf", "OFL.txt",
    "pa-server.sh", "preview-version", "pa_maintenance.py", "assistant_archive.py", "task_trace.py", "media_job.py", "project_review.py",
    "memory_discovery.py", "discovery_job.py", "notification_review.py", "history_terms.py",
    "explore.py", "private_model.py", "method_exam.py", "method_compare.py", "notification-cases.json", "mineru_job.py", "mineru_archive.py", "requirements-mineru.txt", "requirements-media.txt",
)
INSTRUCTIONS = {
    "windows": """这是轻量连接包。已有主服务时，完整解压后双击 PersonalAgent.exe。
需要开始菜单入口时，用 PowerShell 运行 .\\install-chat.ps1。卸载时加 -Uninstall。
想让这台电脑也能保存对话和运行模型，请改用同版本的 windows-x64-setup.exe。""",
    "desktop": """从开始菜单打开 Personal Agent 预览。选择「在这台电脑开始」或「连接已有主服务」。
只有设置本机主服务时才检查 Codex 与 Python。下载前会显示缺少的组件和体积。
更改代理、登录、连接手机和暂停都在「设置 → 管理本机主服务」里。""",
    "linux": """在终端运行 sh install-chat.sh，然后从应用菜单打开 Personal Agent 预览。
只装桌面可加 --client。卸载桌面加 --uninstall，工作区和资料会保留。
只想运行主服务时，在 host 目录中运行 sh pa-server.sh 即可。""",
    "server": """需要 Linux x64、glibc 2.34+。在 server 目录中以普通用户运行 sh pa-server.sh。
菜单会检查 Codex 和 Python，只补齐缺少的组件。按提示选择网络、地址和登录方式。
下次运行 ~/pa 管理主服务。如果同名入口已被占用，使用安装时打印的命令。
换版前先用旧版命令停服务，再用空目录安装。本版备份仅供同版恢复。
需要保留的对话和文件请先单独保存。安装程序不会替你删除旧目录。""",
}


def payload(platform, files):
    instructions = (
        f"Personal Agent {VERSION}\n\n试验预览版，换版从空状态开始。服务端、计算端、客户端须同版。\n"
        f"旧版工作库和备份不能带入。需重新登录服务并配对。\n\n{INSTRUCTIONS[platform]}\n"
        "手机可扫描管理菜单或「设置 → 连接聊天设备」里的二维码。也可填写地址和 11 位连接码。\n"
        "邀请只供本人使用，10 分钟内有效一次。请勿公开二维码、连接码和邀请文件。\n"
        "预览版与 0.16 系列分开安装。请保留旧应用和原有数据。\n\n"
        "安装和换版见同版源码中的 docs/独立服务端与直连.md，构建和验签见 tools/preview/README.md。\n"
        "已发布版本 https://github.com/Ann5t/personal-agent/releases\n"
    )
    return {**files, "README.txt": instructions.encode("utf8")}


def check_build_paths(data, name):
    # Stripped Rust panic locations can still contain the builder's home directory.
    for prefix in (":\\Users\\", "/Users/", "/home/"):
        if prefix.encode() in data or prefix.encode("utf-16le") in data:
            raise ValueError(f"{name} contains a build user path. Rebuild with --remap-path-prefix.")


def content(path):
    if isinstance(path, bytes):
        return path
    if path.is_symlink() or not path.is_file() or not path.stat().st_size:
        raise ValueError("Invalid input " + str(path))
    data = path.read_bytes()
    if path.suffix.lower() == ".exe" or path.name in ("personal-agent-slint", "agent-chat-service"):
        check_build_paths(data, path.name)
    if path.suffix in (".py", ".sh", ".ps1"):
        data = data.replace(b"\r\n", b"\n")
    return data


def tar(path, platform, files):
    with tarfile.open(path, "x:gz") as archive:
        for name, source in payload(platform, files).items():
            data = content(source)
            entry = tarfile.TarInfo(platform + "/" + name)
            entry.size = len(data)
            entry.mode = 0o755 if name.endswith(".sh") or Path(name).name in ("personal-agent-slint", "agent-chat-service") else 0o644
            archive.addfile(entry, io.BytesIO(data))


def stage_linux(folder, args, notices, stem):
    release = folder / VERSION
    helpers = {name: TOOLS / name for name in SERVICE}
    helpers["window_cdp.py"] = ROOT / "crates/runner/src/browser.py"
    with ZipFile(args.dependencies) as source:
        font = source.read("NotoSansSC.ttf")
        if hashlib.sha256(font).hexdigest() != FONT_HASH:
            raise ValueError("Wrong server font")
        client = content(args.linux / "personal-agent-slint")
        if client.count(font) != 1:
            raise ValueError("Build the Linux client with READING_FONT set to the pinned NotoSansSC.ttf")
        helpers["NotoSansSC.ttf"] = font
        helpers["OFL.txt"] = TOOLS / "notices/preview/OFL.txt"
    server = {**notices, "agent-chat-service": args.linux / "agent-chat-service", **helpers}
    tar(release / (stem + "server-linux-x64.tar.gz"), "server", server)
    script = content(TOOLS / "install-chat.sh")
    names = re.search(rb"(?m)^host_files='([^']+)'$", script)
    if not names or sorted(names.group(1).decode().split()) != sorted(server):
        raise ValueError("Linux installer must account for every host file")
    # Reconstruct the second copy from the installed font without shipping it twice.
    tar(folder / "linux-payload.tar.gz", "linux", {
        **notices, "preview-version": TOOLS / "preview-version", "install-chat.sh": script,
        "app.svg": CLIENT / "src/icons/app.svg", "personal-agent-slint": client,
        "host/font.range": f"{client.index(font)} {len(font)} {FONT_HASH}\n".encode("ascii"),
        **{"host/" + name: source for name, source in server.items() if name != "NotoSansSC.ttf"},
    })
    return font


def stage_windows(folder, args, notices, stem):
    release = folder / VERSION
    desktop = payload("desktop", {
        **notices, "preview-version": TOOLS / "preview-version", "PersonalAgent.exe": args.windows,
        "host/agent-chat-service.exe": args.windows_server,
        **{"host/" + name: TOOLS / name for name in windows.HOST_FILES},
    })
    windows.build(release / (stem + "windows-x64-setup.exe"), {name: content(src) for name, src in desktop.items()})
    with ZipFile(release / (stem + "windows-x64.zip"), "x", ZIP_DEFLATED) as bundle:
        for name, source in payload("windows", {
            **notices, "preview-version": TOOLS / "preview-version", "install-chat.ps1": TOOLS / "install-chat.ps1", "PersonalAgent.exe": args.windows
        }).items():
            bundle.writestr("windows/" + name, content(source))


def stage(folder, args):
    release = folder / VERSION
    release.mkdir()
    stem = "personal-agent-" + VERSION + "-"
    notices = {"LICENSE": ROOT / "LICENSE", "COPYING": ROOT / "COPYING", "THIRD-PARTY.txt": args.notices}
    for name, path in notices.items():
        (release / name).write_bytes(content(path))
    font = stage_linux(folder, args, notices, stem)
    stage_windows(folder, args, notices, stem)
    with ZipFile(release / (stem + "browser-clip.zip"), "x", ZIP_DEFLATED) as bundle:
        for name in CLIP_FILES:
            bundle.writestr(name, content(ROOT / "apps/browser-clip" / name))
        bundle.writestr("LICENSE", content(ROOT / "LICENSE"))
    with ZipFile(args.apk) as app, ZipFile(args.apk_arm64) as small:
        shared = {name for name in app.namelist() if not name.endswith("/")
                  and not name.startswith(("META-INF/", "lib/x86_64/"))}
        actual = {name for name in small.namelist() if not name.endswith("/") and not name.startswith("META-INF/")}
        if small.testzip() or actual != shared or any(app.read(n) != small.read(n) for n in shared):
            raise ValueError("ARM64 APK must contain the same application without x86_64")
        if app.testzip() or any(app.read("assets/" + name) != content(path) for name, path in notices.items()):
            raise ValueError("Stale Android resources")
        for arch in ("arm64-v8a", "x86_64"):
            native = app.read(f"lib/{arch}/libreading.so")
            check_build_paths(native, arch + "/libreading.so")
            if native.count(font) != 1:
                raise ValueError(f"Expected exactly one CJK font in {arch}")
    for path, name in ((args.apk, "android.apk"), (args.apk_arm64, "android-arm64.apk"),
                       (args.dependencies, "client-dependencies.zip")):
        shutil.copyfile(path, release / (stem + name))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("windows", "windows-server", "linux", "apk", "apk-arm64", "notices", "dependencies", "out"):
        parser.add_argument("--" + name, type=Path, required=True)
    options = parser.parse_args()
    check_versions()
    subprocess.run(["cargo", "fmt", "--all", "--", "--check"], cwd=ROOT, check=True)
    if options.out.is_symlink() or options.out.exists():
        parser.error("Choose a new staging folder")
    options.out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=options.out.parent) as work:
        tmp = Path(work) / "candidate"
        tmp.mkdir()
        stage(tmp, options)
        tmp.rename(options.out)
    print("Staged", options.out / VERSION)
