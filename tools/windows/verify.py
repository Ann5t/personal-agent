"""Silent per-user installer smoke test. Never registers anything on this machine."""
from __future__ import annotations

import argparse
import hashlib
from pathlib import Path
import subprocess
import tempfile
import time

parser = argparse.ArgumentParser()
parser.add_argument("packages", type=Path)
parser.add_argument("--previous", type=Path)
args = parser.parse_args()


def run(exe, tail="", ok=True):
    task = subprocess.run(f'"{exe.resolve()}" /S {tail}', timeout=60,
                          creationflags=subprocess.CREATE_NO_WINDOW)
    if (task.returncode == 0) != ok:
        raise RuntimeError(f"Unexpected installer status {task.returncode}")


def sha(file):
    return hashlib.sha256(file.read_bytes()).digest()


def installer(folder):
    return folder / f"personal-agent-{folder.name}-windows-x64-setup.exe"


with tempfile.TemporaryDirectory(prefix="pa-setup-") as scratch:
    home = Path(scratch).resolve()
    foreign = home / "occupied" / "app"
    foreign.mkdir(parents=True)
    sentinel = foreign / "personal-agent.exe"
    sentinel.write_bytes(b"not ours")
    run(installer(args.packages), f"/D={foreign.parent}", ok=False)
    assert sentinel.read_bytes() == b"not ours"
    base = home / "安装 检查"
    app = base / "app"
    exe = app / "personal-agent.exe"

    def install(packages):
        assert home in base.resolve().parents
        run(installer(packages), f"/D={base}")
        assert "Desktop=0" in (app / "install.ini").read_text()
        assert not (base / "previous").exists() and not (base / "incoming").exists()
        assert sha(exe) == sha(packages / f"personal-agent-{packages.name}-windows-x64.exe")
        assert sha(app / "THIRD-PARTY.txt") == sha(packages / "THIRD-PARTY.txt")
        if packages == args.packages:
            assert (app / "runtime/python.exe").is_file()
            assert (app / "runtime/LICENSE.txt").stat().st_size > 100

    install(args.previous or args.packages)
    keep = base / "保留我的文件"
    keep.write_text("untouched")
    original = sha(exe)
    ready = home / "ready"
    process = subprocess.Popen([str(exe), "--headless", "--data-dir", str(home / "data"),
                                "--ready-file", str(ready)], creationflags=subprocess.CREATE_NO_WINDOW)
    try:
        for _ in range(160):
            if ready.is_file():
                break
            time.sleep(.05)
        assert ready.is_file()
        run(installer(args.packages), f"/D={base}", ok=False)
        assert process.poll() is None and sha(exe) == original
    finally:
        process.terminate()
        process.wait(timeout=10)
    install(args.packages)
    assert keep.read_text() == "untouched"
    assert home in app.resolve().parents
    run(app / "uninstall.exe", f"_?={app}")
    assert not exe.exists() and not (app / "install.ini").exists()
    assert not (app / "runtime").exists()
    assert keep.read_text() == "untouched" and sentinel.read_bytes() == b"not ours"
    assert (home / "data/assistant.sqlite3").exists()
    print("OK: silent install, busy refusal, upgrade, exact payload, uninstall and preservation")
