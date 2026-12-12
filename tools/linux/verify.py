"""Run install, reopen, stop, upgrade and uninstall without using the real desktop or home."""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import tempfile
import time

parser = argparse.ArgumentParser()
parser.add_argument("package", type=Path)
parser.add_argument("--runner", type=Path)
args = parser.parse_args()
ID = "io.github.ann5t.personalagent"


def run(*cmd, ok=True):
    result = subprocess.run(cmd, env=env, timeout=15, capture_output=True)
    if (result.returncode == 0) != ok:
        raise RuntimeError((cmd[0], result.returncode, result.stderr.decode()))
    return result


def wait_browser(count):
    for _ in range(160):
        if proc.poll() is not None:
            raise RuntimeError("unexpected service exit")
        if log.exists() and len(log.read_text().splitlines()) == count:
            return
        time.sleep(.05)
    raise RuntimeError("browser opener did not run")


with tempfile.TemporaryDirectory(prefix="pa-linux-") as root:
    home = Path(root) / "临时 home"
    data = home / "test data 15%"
    log = home / "launch.log"
    fake = home / "test commands"
    fake.mkdir(parents=True)
    env = {**os.environ, "HOME": str(home), "XDG_DATA_HOME": str(data),
           "PATH": str(fake) + ":" + os.environ["PATH"], "DISPLAY": ":9876", "LOG": str(log)}
    opener = fake / "xdg-open"
    opener.write_text('#!/bin/sh\necho "$1" >> "$LOG"\n')
    opener.chmod(0o755)
    runner = [args.runner] if args.runner else []
    package = home / "download"
    package.mkdir()
    for name in ["install.sh", "personal-agent", "CONTENTS.sha256", "THIRD-PARTY.txt", "mark.svg"]:
        shutil.copy(args.package / name, package / name)
    install = package / "install.sh"
    binary = data / ID / "personal-agent"
    link = home / ".local/bin/personal-agent"
    menu = data / "applications" / (ID + ".desktop")
    if runner:
        run(install, ok=False)  # x64 host must reject the ARM package without emulation.
        (fake / "uname").write_text("#!/bin/sh\necho aarch64\n")
        (fake / "uname").chmod(0o755)
    run(install)
    assert link.resolve() == binary and binary.read_bytes() == (package / "personal-agent").read_bytes()
    launch = next(s[5:] for s in menu.read_text().splitlines() if s.startswith("Exec="))
    assert shlex.split(launch.replace("%%", "%")) == [str(binary)]
    proc = subprocess.Popen([*runner, binary], env=env)
    try:
        wait_browser(1)
        run(*runner, link)
        wait_browser(2)
        first, second = log.read_text().splitlines()
        assert first == second and first.startswith("http://127.0.0.1:")
        assert "退出桌面服务" in run(install, ok=False).stderr.decode()
        run(*runner, link, "--stop")
        assert proc.wait(timeout=10) == 0
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=10)
    db = data / "PersonalAgent/assistant.sqlite3"
    assert db.exists()
    marker = data / "PersonalAgent/keep"
    marker.write_text("personal")
    run(install)
    (package / "mark.svg").write_text("corrupted")
    run(install, ok=False)
    assert binary.read_bytes() == (package / "personal-agent").read_bytes()
    run(install, "--uninstall")
    assert db.exists() and marker.read_text() == "personal"
    assert not menu.exists() and not binary.exists() and not link.is_symlink()
    print("OK: install, menu, double launch, busy, stop, upgrade, tampering and uninstall")
