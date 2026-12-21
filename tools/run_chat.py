import argparse
import subprocess
import sys
import os
from pathlib import Path
import re
import hashlib
from chat_link import PREVIEW, connect

ROOT = Path(__file__).resolve().parents[1]
EXE = ".exe" if os.name == "nt" else ""
REMOTE_HOME = f'$HOME/.local/share/pa-test/{PREVIEW}'


def remote(alias):
    # Never pass a local path or account material as part of the remote command.
    cmd = [
        "ssh",
        "-T",
        "-oBatchMode=yes",
        "-oStrictHostKeyChecking=yes",
        "-oForwardAgent=no",
        "-oClearAllForwardings=yes",
        "-oConnectTimeout=12",
        "-oServerAliveInterval=10",
        "-oServerAliveCountMax=3",
        alias,
        f'env CODEX_HOME="{REMOTE_HOME}/login" agent-chat-service',
    ]
    return cmd


def linux_command(service):
    return ["wsl.exe", "-e", "sh", "-lc",
            f'export CODEX_HOME="{REMOTE_HOME}/login"; '
            'export PATH="$HOME/.local/share/pa-test/bin:$PATH"; '
            'exec "$@"', "pa", service]


def require_preview(command, env):
    result = subprocess.run([*command, "--version"], env=env, stdin=subprocess.DEVNULL,
                            stdout=subprocess.PIPE, check=True, timeout=20)
    if result.stdout.strip() != PREVIEW.encode("ascii"):
        raise SystemExit(f"请重新构建同版客户端和服务端（{PREVIEW}）。")


def main():
    parser = argparse.ArgumentParser(description="Start the local development chat")
    default = ROOT.parent / "PersonalAgent-Dev"
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--data-dir", type=Path, default=default)
    group.add_argument("--ssh", metavar="HOST_ALIAS")
    group.add_argument("--wsl", metavar="LINUX_BINARY")
    parser.add_argument("--device", default="desktop", help="Local client profile")
    parser.add_argument("--wsl-dir", help="Separate Linux data directory for development")
    args = parser.parse_args()
    ui = ROOT / "target/slint/debug" / ("personal-agent-slint" + EXE)
    env = os.environ.copy()
    for name in ("OPENAI_API_KEY", "CODEX_API_KEY", "CODEX_ACCESS_TOKEN"):
        env.pop(name, None)
    directory = None
    if args.wsl:
        if not args.wsl.startswith("/") or (args.wsl_dir and not args.wsl_dir.startswith("/")):
            parser.error("Use absolute Linux paths")
        service = linux_command(args.wsl)
        if args.wsl_dir:
            directory = args.wsl_dir.rstrip("/") + "/" + PREVIEW + "/data"
    elif args.ssh:
        if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*", args.ssh):
            parser.error("Specify a configured SSH host alias")
        service = remote(args.ssh)
    else:
        root = args.data_dir.resolve() / PREVIEW
        directory = str(root / "data")
        home = root / "model"
        home.mkdir(parents=True, exist_ok=True, mode=0o700)
        env["CODEX_HOME"] = str(home)
        env.setdefault("PA_MEDIA_PYTHON", sys.executable)
        env.setdefault("PA_MEDIA_WORKER", str(ROOT / "tools" / "media_job.py"))
        env.setdefault("PA_MINERU_PYTHON", sys.executable)
        env.setdefault("PA_MINERU_WORKER", str(ROOT / "tools" / "mineru_job.py"))
        service = [str(ROOT / "target/debug" / ("agent-chat-service" + EXE))]
    require_preview([ui], env)
    try:
        require_preview(service, env)
    except (subprocess.TimeoutExpired, subprocess.CalledProcessError) as error:
        # An unreachable host can still open a local draft. A positively
        # identified different release was rejected above, before cache load.
        if not args.ssh or getattr(error, "returncode", 255) != 255:
            raise
    cmd = [*service, "--stdio"] + ([directory] if directory else [])
    identity = hashlib.sha256(repr((cmd, args.device)).encode()).hexdigest()
    profile = Path.home() / ".personal-agent" / "clients" / PREVIEW / identity
    return connect(cmd, ui, profile, env)


if __name__ == "__main__":
    raise SystemExit(main())
