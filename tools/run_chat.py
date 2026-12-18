import argparse
import sys
import os
from pathlib import Path
import re
import hashlib
from chat_link import connect

ROOT = Path(__file__).resolve().parents[1]
EXE = ".exe" if os.name == "nt" else ""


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
        "agent-chat-service --stdio",
    ]
    return cmd


def linux_command(service, directory=None):
    return ["wsl.exe", "-e", "sh", "-lc",
            'export CODEX_HOME="$HOME/.local/share/pa-test/login"; '
            'export PATH="$HOME/.local/share/pa-test/bin:$PATH"; '
            'exec "$@"', "pa", service, "--stdio"] + ([directory] if directory else [])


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
    if args.wsl:
        if not args.wsl.startswith("/") or (args.wsl_dir and not args.wsl_dir.startswith("/")):
            parser.error("Use absolute Linux paths")
        cmd = linux_command(args.wsl, args.wsl_dir)
    elif args.ssh:
        if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*", args.ssh):
            parser.error("Specify a configured SSH host alias")
        cmd = remote(args.ssh)
    else:
        data = args.data_dir.resolve()
        home = data / "model"
        home.mkdir(parents=True, exist_ok=True, mode=0o700)
        env["CODEX_HOME"] = str(home)
        env.setdefault("PA_MEDIA_PYTHON", sys.executable)
        env.setdefault("PA_MEDIA_WORKER", str(ROOT / "tools" / "media_job.py"))
        env.setdefault("PA_MINERU_PYTHON", sys.executable)
        env.setdefault("PA_MINERU_WORKER", str(ROOT / "tools" / "mineru_job.py"))
        cmd = [str(ROOT / "target/debug" / ("agent-chat-service" + EXE)), "--stdio", str(data)]
    identity = hashlib.sha256(repr((cmd, args.device)).encode()).hexdigest()
    profile = Path.home() / ".personal-agent" / "clients" / identity
    return connect(cmd, ui, profile, env)


if __name__ == "__main__":
    raise SystemExit(main())
