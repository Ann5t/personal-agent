"""Exercise the exact Linux service installer using a disposable user manager.

Starts a transient systemd unit with PrivateNetwork, a dedicated unit search
path and a temporary HOME. No user account, global install or linger changes.
Intended for a Linux x64 CI machine with systemd, run as root.
"""

from __future__ import annotations

import argparse
from contextlib import contextmanager
import os
from pathlib import Path
import pty
import re
import select
import shutil
import subprocess
import tempfile
import time
import uuid

parser = argparse.ArgumentParser()
parser.add_argument("package", type=Path)
args = parser.parse_args()
if not __debug__ or os.geteuid() or not hasattr(os, "setns"):
    raise SystemExit("Use Python 3.12+ as root in a Linux test VM, without -O.")


@contextmanager
def isolated_user(home):
    unit = "pa-test-" + str(uuid.uuid4()) + ".service"
    cfg = home / "config/systemd/user"
    cfg.mkdir(parents=True)
    for target in ("default", "basic", "shutdown"):
        (cfg / (target + ".target")).write_text("[Unit]\nDescription=Test target\nDefaultDependencies=no\n")
    runtime = home / "run"
    runtime.mkdir(mode=0o700)
    for entry in [home, *home.rglob("*")]:
        os.chown(entry, 65534, 65534)
    env = {
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home / "config"),
        "XDG_RUNTIME_DIR": str(runtime),
        "XDG_DATA_HOME": str(home / "data"),
        "SYSTEMD_UNIT_PATH": str(cfg),
        "PATH": "/usr/bin:/bin",
        "USER": "nobody",
    }
    private = runtime / "systemd/private"
    command = [
        "systemd-run",
        "--wait",
        "--quiet",
        "--pipe",
        "--collect",
        "--service-type=exec",
        "--unit=" + unit,
        "--uid=nobody",
        "--property=Delegate=yes",
        "--property=PrivateNetwork=yes",
        "--property=RuntimeMaxSec=180s",
        "--property=TimeoutStopSec=2s",
        "--property=KillMode=control-group",
        *[f"--setenv={k}={v}" for k, v in env.items()],
        "/usr/lib/systemd/systemd",
        "--user",
        "--log-target=console",
    ]
    supervisor = subprocess.Popen(command, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(100):
            if private.is_socket() or supervisor.poll() is not None:
                break
            time.sleep(0.05)
        assert private.is_socket() and supervisor.poll() is None
        pid = int(subprocess.check_output(["systemctl", "show", unit, "-p", "MainPID", "--value"]))
        assert pid > 1
        namespace = Path(f"/proc/{pid}/ns/net")
        assert namespace.stat().st_ino != Path("/proc/self/ns/net").stat().st_ino
        with namespace.open() as ns:
            prev = os.open("/proc/self/ns/net", os.O_RDONLY)
            try:
                os.setns(ns.fileno(), os.CLONE_NEWNET)
                assert subprocess.check_output(["ip", "-br", "link"]).split()[0] == b"lo"
                assert not subprocess.check_output(["ip", "route"]).strip()
                for ipargs in (
                    ["link", "add", "lab", "type", "dummy"],
                    ["link", "set", "lab", "up"],
                    ["addr", "add", "10.20.30.2/24", "dev", "lab"],
                ):
                    subprocess.run(["ip", *ipargs], check=True)
                yield env
            finally:
                os.setns(prev, os.CLONE_NEWNET)
                os.close(prev)
    finally:
        if supervisor.poll() is None:
            subprocess.run(
                ["systemctl", "stop", unit],
                check=False,
                timeout=10,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
        supervisor.wait(timeout=10)


def terminal(env, command, inputs="", expected=True):
    master, slave = pty.openpty()
    proc = subprocess.Popen(
        command,
        cwd=env["HOME"],
        env=env,
        user=65534,
        group=65534,
        extra_groups=[],
        stdin=slave,
        stdout=slave,
        stderr=slave,
    )
    try:
        if inputs:
            os.write(master, inputs.encode())
        data = b""
        end = time.monotonic() + 20
        while time.monotonic() < end:
            if select.select([master], [], [], 0.1)[0]:
                data += os.read(master, 8192)
            elif proc.poll() is not None:
                break
        public = re.sub(r"PA1\|[^\r\n]+", "<one-time code>", data.decode(errors="replace"))
        if proc.poll() is None or (proc.poll() == 0) != expected:
            raise RuntimeError("Installer did not finish as expected. " + public[-600:])
        return public
    finally:
        os.close(master)
        os.close(slave)
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=5)


def test(home):
    package = home / "package"
    package.mkdir()
    for name in ("personal-agent", "install.sh", "CONTENTS.sha256", "mark.svg", "THIRD-PARTY.txt"):
        shutil.copy(args.package / name, package / name)
    with isolated_user(home) as env:
        installer = package / "install.sh"
        exe = home / ".local/bin/personal-agent"
        session = home / "run/io.github.ann5t.personalagent/session"
        unit = home / "config/systemd/user/personal-agent.service"
        db = home / "data/PersonalAgent/assistant.sqlite3"
        unit.write_text("# unrelated\n")
        terminal(env, [installer, "--server"], expected=False)
        assert unit.read_text() == "# unrelated\n"
        unit.unlink()
        output = terminal(env, [installer, "--server"], "主服务\n11.20.30.40\n\ny\n")
        assert "<one-time code>" in output
        assert (session.stat().st_mode & 0o777) == 0o600
        assert db.exists() and unit.exists()
        assert "PA1|" not in unit.read_text()
        assert "11.20.30.40:18443" in terminal(env, [exe, "--list-devices"])
        assert "<one-time code>" in terminal(env, [exe, "--connection-code"])
        print(
            "PASS: user service, own private namespace, terminal setup, initial and subsequent codes.",
            flush=True,
        )
        old_session = session.read_bytes()
        mark = package / "mark.svg"
        original = mark.read_bytes()
        mark.write_bytes(b"changed")
        terminal(env, [installer, "--server"], expected=False)
        assert session.read_bytes() == old_session
        mark.write_bytes(original)
        upgraded = terminal(env, [installer, "--server"])
        assert "<one-time code>" not in upgraded
        assert session.read_bytes() != old_session
        assert "11.20.30.40:18443" in terminal(env, [exe, "--list-devices"])
        assert "已停止" in terminal(env, [exe, "--stop-sharing"], "y\n")
        assert "已关闭" in terminal(env, [exe, "--list-devices"])
        terminal(env, [installer, "--uninstall"])
        assert db.exists() and not session.exists() and not exe.exists() and not unit.exists()
        print(
            "PASS: no takeover of an unrelated unit, bad payload rejected before stop, upgrade, stop and uninstall preserve data.",
            flush=True,
        )


with tempfile.TemporaryDirectory(prefix="pa-service-", dir="/tmp") as tmp:
    test(Path(tmp))
