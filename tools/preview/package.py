"""Stage only allowlisted release files. Signing is a separate, local step."""
from __future__ import annotations

import argparse
import hashlib
import io
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
from zipfile import ZipFile, ZIP_DEFLATED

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
    "windows": """解压整个 ZIP，双击 PersonalAgent.exe 即可打开。
如需安装到开始菜单，用 PowerShell 运行 .\\install-chat.ps1。
预览版各自安装。请打开带本版版本号的快捷方式。用本包卸载时加 -Uninstall。
""",
    "linux": """在终端运行 sh install-chat.sh，在应用菜单打开 Personal Agent 预览。
预览版各自安装。客户端内含中文字体，无需另外安装。卸载本版时加 --uninstall。
""",
    "server": """需要 Linux x64、glibc 2.34+、Python 3.11+ 和支持工具隔离的 Codex CLI。
已验证 Linux CLI 0.179.0 的隔离能力。若提示无法隔离，请更新 CLI 和配套工具后重启服务。
换版请用空目录安装，重新登录和配对。备份仅供同版恢复，核对后才能启用。
有旧预览版时，先用旧版 pa disable 停服务，前台运行的服务或计算端直接退出。
用普通用户进入 server 目录，依次运行
  sh pa-server.sh install
  export PATH="$HOME/.local/share/personal-agent/$(cat preview-version)/bin:$PATH"
  pa login
可选工程工具需在执行设备上运行 pa tools-check 检查。
可选的独立窗口在 Linux 主服务上运行。执行 pa window-check 检查浏览器、计算器和临时文稿。

手机连接时，把示例地址换成这台主机上手机能访问的局域网或专用网络地址
  PA_LISTEN=192.168.1.20:38126 pa enable
  pa pair

只在同一台电脑上用时，运行 pa enable，再运行 pa invite-file。
无 systemd 时用 start 代替 enable，在第二个终端设置相同 PATH 后生成邀请。
""",
}


def payload(platform, files):
    instructions = (
        f"Personal Agent {VERSION}\n\n试验预览版，换版从空状态开始。服务端、计算端、客户端须同版。\n"
        f"旧版工作库和备份不能带入。需重新登录服务并配对。\n\n{INSTRUCTIONS[platform]}\n"
        "手机扫 pa pair 显示的二维码。同一台电脑上，打开 pa invite-file 生成的文件。\n"
        "不能扫码时运行 pa pair --code，填写地址和 11 位连接码。邀请仅限本人使用，10 分钟内有效一次。\n"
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
            entry.mode = 0o755 if name.endswith(".sh") or name in ("personal-agent-slint", "agent-chat-service") else 0o644
            archive.addfile(entry, io.BytesIO(data))


def stage(folder, args):
    release = folder / VERSION
    release.mkdir()
    stem = "personal-agent-" + VERSION + "-"
    notices = {"LICENSE": ROOT / "LICENSE", "COPYING": ROOT / "COPYING", "THIRD-PARTY.txt": args.notices}
    for name, path in notices.items():
        (release / name).write_bytes(content(path))
    tar(folder / "linux-payload.tar.gz", "linux", {
        **notices, "preview-version": TOOLS / "preview-version", "install-chat.sh": TOOLS / "install-chat.sh", "app.svg": CLIENT / "src/icons/app.svg",
        "personal-agent-slint": args.linux / "personal-agent-slint",
    })
    helpers = {name: TOOLS / name for name in SERVICE}
    helpers["window_cdp.py"] = ROOT / "crates/runner/src/browser.py"
    with ZipFile(args.dependencies) as source:
        font = source.read("NotoSansSC.ttf")
        if hashlib.sha256(font).hexdigest() != FONT_HASH:
            raise ValueError("Wrong server font")
        if (args.linux / "personal-agent-slint").read_bytes().count(font) != 1:
            raise ValueError("Build the Linux client with READING_FONT set to the pinned NotoSansSC.ttf")
        helpers["NotoSansSC.ttf"] = font
        helpers["OFL.txt"] = TOOLS / "notices/preview/OFL.txt"
    tar(release / (stem + "server-linux-x64.tar.gz"), "server", {
        **notices, "agent-chat-service": args.linux / "agent-chat-service", **helpers
    })
    with ZipFile(release / (stem + "windows-x64.zip"), "x", ZIP_DEFLATED) as bundle:
        for name, source in payload("windows", {
            **notices, "preview-version": TOOLS / "preview-version", "install-chat.ps1": TOOLS / "install-chat.ps1", "PersonalAgent.exe": args.windows
        }).items():
            bundle.writestr("windows/" + name, content(source))
    with ZipFile(release / (stem + "browser-clip.zip"), "x", ZIP_DEFLATED) as bundle:
        for name in CLIP_FILES:
            bundle.writestr(name, content(ROOT / "apps/browser-clip" / name))
        bundle.writestr("LICENSE", content(ROOT / "LICENSE"))
    with ZipFile(args.apk) as app:
        if app.testzip() or any(app.read("assets/" + name) != content(path) for name, path in notices.items()):
            raise ValueError("Stale Android resources")
        for arch in ("arm64-v8a", "x86_64"):
            native = app.read(f"lib/{arch}/libreading.so")
            check_build_paths(native, arch + "/libreading.so")
            if native.count(font) != 1:
                raise ValueError(f"Expected exactly one CJK font in {arch}")
    for path, name in ((args.apk, "android.apk"), (args.dependencies, "client-dependencies.zip")):
        shutil.copyfile(path, release / (stem + name))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("windows", "linux", "apk", "notices", "dependencies", "out"):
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
