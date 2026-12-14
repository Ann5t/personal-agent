"""Exercise the exact Linux service installer using a disposable user manager.

Starts a transient systemd unit with PrivateNetwork, a dedicated unit search
path and a temporary HOME. No user account, global install or linger changes.
Intended for a Linux x64 CI machine with systemd, run as root.
"""

from __future__ import annotations

import argparse
import json
import urllib.request
from contextlib import contextmanager
import os
from pathlib import Path
import pty
import re
import select
import shutil
import socketserver
import subprocess
import tempfile
import threading
import time
import uuid

parser = argparse.ArgumentParser()
parser.add_argument("package", type=Path)
parser.add_argument("--installer", type=Path)
parser.add_argument("--previous", type=Path, help="Unpacked previous release for real upgrade tests")
args = parser.parse_args()
if args.previous and not args.installer:
    parser.error("--previous requires the new .run file via --installer")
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


def local(session, op, **values):
    url, token = session.read_text().split("#")
    req = urllib.request.Request(url + "api", json.dumps(dict(op=op, **values)).encode(), {
        "Content-Type": "application/json", "Authorization": "Bearer " + token,
    })
    with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(req, timeout=10) as response:
        return json.load(response)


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
        output = terminal(env, [installer, "--server"], "主设备\n11.20.30.40\n\ny\nn\n")
        assert "<one-time code>" in output
        assert (session.stat().st_mode & 0o777) == 0o600
        assert db.exists() and unit.exists()
        entry = home / "personal-agent"
        assert entry.resolve() == exe.resolve() and shutil.which("personal-agent", path=env["PATH"]) is None
        assert "备份与恢复" in terminal(env, [entry], "0\n")
        assert "<one-time code>" in terminal(env, [entry], "1\n1\n\n0\n0\n")
        assert "PA1|" not in unit.read_text()
        assert "11.20.30.40:18443" in terminal(env, [exe, "--list-devices"])
        options = terminal(env, [entry], "4\n0\n0\n")
        assert "从 GitHub 检查并更新" in options and ".run 安装包" in options
        assert "取消" in terminal(env, [entry], "2\n4\n\n11.20.30.55\n18444\nn\n\n0\n0\n")
        assert "11.20.30.40:18443" in terminal(env, [exe, "--list-devices"])
        terminal(env, [exe, "--change-address"], "\n11.20.30.56\n43\ny\n", expected=False)
        assert "11.20.30.40:18443" in terminal(env, [exe, "--list-devices"])
        assert "<one-time code>" in terminal(env, [exe, "--change-address"], "\n11.20.30.56\n18443\ny\n")
        assert "11.20.30.56:18443" in terminal(env, [exe, "--list-devices"])
        assert "<one-time code>" in terminal(env, [exe, "--change-address"], "\n11.20.30.40\n18443\ny\n")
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
        assert "沿用原主设备设置" in upgraded
        project = local(session, "create", kind="project", title="一台服务器的测试")
        pw = "temporary-12345"
        backup = home / "my project.pabackup"
        terminal(env, [entry, "--backup"], f"{backup}\n{pw}\n{pw}\n")
        assert backup.stat().st_mode & 0o077 == 0
        assert project["id"].encode() not in backup.read_bytes()
        assert "取消" in terminal(env, [entry, "--uninstall"], "2\nn\n")
        assert db.exists() and session.exists()
        if args.installer:
            package_file = home / "upgrade with spaces.run"
            payload = args.installer.read_bytes()
            package_file.write_bytes(payload[:-1] + bytes([payload[-1] ^ 1]))
            old = session.read_bytes()
            assert "签名" in terminal(env, [entry, "--update", package_file], expected=False)
            assert session.read_bytes() == old
            package_file.write_bytes(payload)
            cancel = terminal(env, [entry], f"4\n2\n{package_file}\nn\n\n0\n")
            assert "已取消" in cancel and session.read_bytes() == old
            done = terminal(env, [entry], f"4\n2\n{package_file}\ny\n\n0\n")
            assert "已更新后台服务" in done and "退出菜单" in done
            assert session.read_bytes() != old
            assert local(session, "overview")["spaces"][0]["id"] == project["id"]
            assert not list(home.glob(".personal-agent-setup.*"))
        terminal(env, [entry, "--uninstall"], "1\ny\n")
        assert db.exists() and not entry.is_symlink() and not unit.exists()
        terminal(env, [installer, "--server"])
        assert local(session, "overview")["spaces"][0]["id"] == project["id"]
        terminal(env, [entry, "--uninstall"], "2\nRESET\n")
        assert not db.exists() and len(list((home / "data").glob("PersonalAgent.saved.*"))) == 1
        terminal(env, [installer, "--choose"], "1\n主设备\n11.20.30.40\n\ny\nn\n")
        assert not local(session, "overview")["spaces"]
        terminal(env, [entry, "--restore"], f"{backup}\n{pw}\ny\n")
        assert local(session, "overview")["spaces"][0]["title"] == project["title"]
        print("PASS: menu, cancellation, portable encrypted backup, reinstall, reset and restore.",flush=True)
        assert "11.20.30.40:18443" in terminal(env, [exe, "--list-devices"])
        assert "已停止" in terminal(env, [exe, "--stop-sharing"], "y\n")
        assert "已关闭" in terminal(env, [exe, "--list-devices"])
        terminal(env, [installer, "--uninstall"])
        assert db.exists() and not session.exists() and not exe.exists() and not unit.exists()
        print(
            "PASS: no takeover of an unrelated unit, bad payload rejected before stop, upgrade, stop and uninstall preserve data.",
            flush=True,
        )


def check_service_proxy(home):
    """Real user unit and real ChatGPT checks, with a loopback CONNECT sink."""
    package = home / "package"
    package.mkdir()
    for name in ("personal-agent", "install.sh", "CONTENTS.sha256", "mark.svg", "THIRD-PARTY.txt"):
        shutil.copy(args.package / name, package / name)
    entry = home / "personal-agent"
    session = home / "run/io.github.ann5t.personalagent/session"
    choice = home / "data/io.github.ann5t.personalagent/https-proxy.env"
    observed = []

    class Sink(socketserver.StreamRequestHandler):
        def handle(self):
            self.connection.settimeout(3)
            request = self.rfile.readline(512).split()
            if not request:  # TCP availability check before saving
                return
            if len(request) != 3 or request[0] != b"CONNECT":
                observed.append(b"unexpected")
                return
            observed.append(request[1])
            for _ in range(32):
                if self.rfile.readline(4096) in (b"\r\n", b""):
                    break
            self.wfile.write(b"HTTP/1.1 502 Test only\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")

    with isolated_user(home) as env, socketserver.ThreadingTCPServer(("127.0.0.1", 0), Sink) as proxy:
        assert not subprocess.check_output(["ip", "route", "show", "default"]).strip()
        threading.Thread(target=proxy.serve_forever, daemon=True).start()
        try:
            address = f"http://127.0.0.1:{proxy.server_address[1]}"
            ssh = {**env, "HTTPS_PROXY": address, "https_proxy": address,
                   "ALL_PROXY": "socks5://user:do-not-save@127.0.0.1:7891",
                   "NO_PROXY": "localhost,internal.test"}
            installer = package / "install.sh"
            # Pressing Enter must leave the default unchanged and not start a probe.
            output = terminal(ssh, [installer, "--server"], "\n主设备\n11.20.30.40\n\ny\nn\n")
            assert "主设备访问外部 HTTPS" in output and "<one-time code>" in output
            assert "do-not-save" not in output and not observed
            assert "HTTPS_PROXY" not in choice.read_text()
            original = session.read_bytes()
            terminal(ssh, [entry], "2\n7\n1\nn\n0\n0\n0\n")
            assert original == session.read_bytes() and "HTTPS_PROXY" not in choice.read_text()
            output = terminal(ssh, [entry], "2\n7\n1\ny\n2\n0\n0\n0\n")
            assert output.count("选用本机代理") == 2 and "do-not-save" not in output
            expected = [b"api.openai.com:443", b"auth.openai.com:443"]
            assert sorted(observed) == expected
            assert session.read_bytes() != original
            assert choice.stat().st_mode & 0o777 == 0o600
            settings = choice.read_text()
            assert address in settings and "internal.test" in settings and "do-not-save" not in settings
            # Restart from an environment with no proxy variables, as after logout.
            output = terminal(env, [installer, "--upgrade"])
            assert "主设备访问外部 HTTPS" not in output and choice.read_text() == settings
            observed.clear()
            status = local(session, "chatgpt", input={"action": "check"})
            assert all("选用本机代理" in status[k] for k in ("auth", "models"))
            assert sorted(observed) == expected and address not in str(status)
            terminal(env, [entry, "--proxy"], "3\ny\n0\n")
            assert "HTTPS_PROXY" not in choice.read_text()
            observed.clear()
            output = terminal(ssh, [entry, "--proxy"], "2\n0\n")
            assert output.count("未指定代理") == 2 and not observed
            terminal(env, [installer, "--uninstall"])
            assert not choice.exists()
            print("PASS: opt-in only, cancel, proxy CONNECTs, no credentials, upgrade, reset and uninstall.", flush=True)
        finally:
            proxy.shutdown()


def check_existing(home, uninstall_first):
    previous = home / "installed version"
    previous.mkdir()
    for name in ("personal-agent", "install.sh", "CONTENTS.sha256", "mark.svg", "THIRD-PARTY.txt"):
        shutil.copy(args.previous / name, previous / name)
    current = home / "new installer.run"
    shutil.copyfile(args.installer, current)
    with isolated_user(home) as env:
        assert not shutil.which("personal-agent", path=env["PATH"])
        old = previous / "install.sh"
        session = home / "run/io.github.ann5t.personalagent/session"
        terminal(env, [old, "--server"], "临时主设备\n11.20.30.40\n\ny\n")
        before = local(session, "create", kind="project", title="原有项目")
        if uninstall_first:
            terminal(env, [old, "--uninstall"])
            assert not session.exists()
        # Start the same single file a user downloads, without flags or editing PATH.
        result = terminal(env, ["/bin/sh", current], "1\n")
        assert ("沿用原主设备设置" if uninstall_first else "已更新后台服务") in result
        assert "<one-time code>" not in result
        entry = home / "personal-agent"
        assert entry.read_bytes() == (args.package / "personal-agent").read_bytes()
        output = terminal(env, [entry], "1\n1\n\n1\n\n2\n\n0\n0\n")
        assert output.count("<one-time code>") == 2
        assert "11.20.30.40:18443" in output
        # Change only backup permission and return through both menus. Opening
        # the menu again must show the saved setting without issuing a code.
        output = terminal(env, [entry], "1\n4\n1\nn\n2\ny\n0\n0\n0\n")
        assert "已连接设备的权限" in output and "<one-time code>" not in output
        settings = terminal(env, [entry], "1\n4\n0\n0\n0\n")
        assert re.search(r"管理设备（添加和移除）\s+已关闭", settings)
        assert re.search(r"导出加密备份\s+已开启", settings)
        assert "11.20.30.40:18443" in terminal(env, [entry], "2\n1\n\n0\n0\n")
        assert local(session, "overview")["spaces"][0]["id"] == before["id"]
        terminal(env, [entry], "5\n1\ny\n")
        assert not entry.exists() and not session.exists()
        print("PASS: previous release", "reinstall" if uninstall_first else "upgrade",
              "kept data, address, single code type and separate permission controls without PATH", flush=True)


if args.previous:
    for remove in (False, True):
        with tempfile.TemporaryDirectory(prefix="pa-reinstall-", dir="/tmp") as tmp:
            check_existing(Path(tmp), remove)

with tempfile.TemporaryDirectory(prefix="pa-service-", dir="/tmp") as tmp:
    test(Path(tmp))

with tempfile.TemporaryDirectory(prefix="pa proxy ", dir="/tmp") as tmp:
    check_service_proxy(Path(tmp))
