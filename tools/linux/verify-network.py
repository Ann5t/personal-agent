"""Sealed Linux integration test. No route to the host LAN or the Internet.

Run with unshare --net python3 tools/linux/verify-network.py <Linux x64 executable>.
Requires root inside WSL or a test VM, Python 3.12+, iproute2 and systemd socket tools.
The two client namespaces have only a /32 route to the simulated public address.
"""

from __future__ import annotations

import argparse
import contextlib
import os
from pathlib import Path
import pty
import re
import runpy
import select
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import uuid

TOOLS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(TOOLS))
from test_device import Device, wait  # noqa: E402

parser = argparse.ArgumentParser()
parser.add_argument("executable", type=Path)
parser.add_argument("--arm-host", type=Path)
parser.add_argument("--runner", type=Path)
parser.add_argument("--project", action="store_true",help="five stations, Chromium, one link loss and a concurrent restore")
args = parser.parse_args()
if not __debug__ or (not args.runner) != (not args.arm_host):
    raise SystemExit("Run without -O. Use --arm-host and --runner together.")
if (
    socket.if_nameindex() != [(1, "lo")]
    or subprocess.check_output(["ip", "route", "list", "table", "all"]).strip()
):
    raise SystemExit("A new, empty network namespace is required. Run with unshare --net.")
PUBLIC = "11.20.30.40"  # Synthetic only, isolated by the check above.
PORT = 18443
ENDPOINT = f"{PUBLIC}:{PORT}"


def ip(*cmd):
    subprocess.run(["ip", *cmd], check=True, timeout=8)


def stop(process):
    if process.poll() is None:
        process.terminate()
        process.wait(timeout=5)


@contextlib.contextmanager
def switch(namespace):
    prev = os.open("/proc/thread-self/ns/net", os.O_RDONLY)
    try:
        os.setns(namespace, os.CLONE_NEWNET)
        yield
    finally:
        os.setns(prev, os.CLONE_NEWNET)
        os.close(prev)


def station(stack, number):
    gateway = f"10.{number}.0.1"
    client = f"10.{number}.0.2"
    child = subprocess.Popen(["unshare", "--net", "--", "sleep", "360"])
    stack.callback(stop, child)
    path = Path(f"/proc/{child.pid}/ns/net")
    wait(lambda: path.stat().st_ino != Path("/proc/self/ns/net").stat().st_ino)
    namespace = os.open(path, os.O_RDONLY)
    stack.callback(os.close, namespace)
    nic = f"line{number}"
    ip("link", "add", nic, "type", "veth", "peer", "name", "station")
    ip("link", "set", "station", "netns", str(child.pid))
    ip("addr", "add", gateway + "/30", "dev", nic)
    ip("link", "set", nic, "up")
    with switch(namespace):
        ip("link", "set", "lo", "up")
        ip("addr", "add", client + "/30", "dev", "station")
        ip("link", "set", "station", "up")
        if number != 50:
            ip("route", "add", PUBLIC + "/32", "via", gateway)
            for address in ("10.50.0.2", "10.60.0.2" if number == 70 else "10.70.0.2"):
                with socket.socket() as sock:
                    sock.settimeout(1)
                    assert sock.connect_ex((address, PORT)) == 101  # ENETUNREACH
    return namespace


class Node(Device):
    def __init__(self, stack, number, root):
        self.namespace = station(stack, number)
        self.name = str(number)
        arm = number == 50 and args.arm_host
        super().__init__(root / self.name, arm or args.executable, runner=args.runner if arm else None)
        self.home.mkdir()
        if number in (70,80):
            # The worker runs as an unprivileged account in an empty HOME.
            os.chown(self.home, 65534, 65534)
            self.runner = [
                "setpriv",
                "--reuid=65534",
                "--regid=65534",
                "--clear-groups",
                "env",
                f"HOME={self.home}",
            ]
        stack.callback(self.stop)
        self.start()

    def start(self):
        with switch(self.namespace):
            return super().start()

    def request(self, *values):
        with switch(self.namespace):
            return super().request(*values)

    def terminal(self, command, inputs="", *extra):
        # A private PTY is necessary because the CLI deliberately refuses to
        # emit connection codes in non-interactive logs.
        ready = next(
            p for p in self.home.iterdir() if len(p.name) == 36 and p.read_text().endswith(self.token)
        )
        master, slave = pty.openpty()
        try:
            with switch(self.namespace):
                proc = subprocess.Popen(
                    [*self.runner, str(self.executable.resolve()), command, *extra, "--ready-file", str(ready)],
                    stdin=slave,
                    stdout=slave,
                    stderr=slave,
                )
            try:
                if inputs:
                    os.write(master, inputs.encode())
                end = time.monotonic() + 30
                data = b""
                while time.monotonic() < end:
                    if select.select([master], [], [], 0.1)[0]:
                        data += os.read(master, 8192)
                    elif proc.poll() is not None:
                        break
                if proc.poll() != 0:
                    safe = re.sub(r"PA1\|[^\r\n]+", "<redacted>", data.decode(errors="replace"))
                    raise RuntimeError(command + " failed: " + safe[-400:])
                return data.decode()
            finally:
                stop(proc)
        finally:
            os.close(master)
            os.close(slave)


def verify(stack, root):
    ip("link", "set", "lo", "up")
    ip("address", "add", PUBLIC + "/32", "dev", "lo")
    host, phone, worker = [Node(stack, n, root) for n in [50, 60, 70]]
    assert host.manage("status")["addresses"] == ["10.50.0.2", "127.0.0.1"]
    proxy = subprocess.Popen(
        [
            "systemd-socket-activate",
            "-l",
            ENDPOINT,
            "/usr/lib/systemd/systemd-socket-proxyd",
            f"10.50.0.2:{PORT}",
        ],
        stderr=subprocess.DEVNULL,
    )
    stack.callback(stop, proxy)
    print("PASS: private host and mutually unreachable clients. Only the test EIP is routed.", flush=True)
    with switch(host.namespace):
        fixture = runpy.run_path(str(TOOLS / "test-provider.py"))
        provider = fixture["ThreadingHTTPServer"](("127.0.0.1", 0), fixture["Fixture"])
        threading.Thread(target=provider.serve_forever, daemon=True).start()
        stack.callback(provider.server_close)
        stack.callback(provider.shutdown)
    output = host.terminal("--setup-server", f"Server\n{PUBLIC}\n\ny\nn\n")
    code = next(line for line in output.splitlines() if line.startswith("PA1|"))
    assert code.split("|")[1] == ENDPOINT
    assert host.manage("status")["host"]["address"] == "10.50.0.2:18443"
    phone.manage("join", code=code, name="手机", confirmed=ENDPOINT)
    phone.workspace = phone.manage("poll")["active"]["id"]
    assert phone.api("overview")["linked"]["id"] == phone.workspace
    phone.api(
        "configure",
        input={
            "service": {
                "name": "测试",
                "api": "chat",
                "models": [{"id": "qa"}],
                "endpoint": f"http://127.0.0.1:{provider.server_port}/v1",
            }
        },
    )
    assert phone.api("overview")["client_access"] == {"devices": True, "backup": False}
    host.terminal("--client-access", "1\ny\n0\n")
    assert phone.api("overview")["client_access"] == {"devices": False, "backup": False}
    assert "已改名" in phone.terminal("--rename-device","1\n外出手机\n")
    assert "外出手机" in host.terminal("--list-devices")
    assert "移除本机" in phone.terminal("--remove-device","1\nn\n")
    assert "选择设备序号" in host.terminal("--remove-device","\n")
    assert len(host.manage("status")["host"]["peers"]) == 1
    assert "已开启" in host.terminal("--client-access", "2\nn\n1\ny\n0\n")
    assert phone.api("overview")["client_access"] == {"devices": True, "backup": False}
    issued = phone.api("members", action="issue")
    worker.terminal("--join", "执行电脑\n" + issued["code"] + "\ny\ny\n")
    worker.workspace = worker.manage("current")["active"]["id"]
    assert worker.workspace == phone.workspace
    assert worker.api("overview")["linked"]["id"] == phone.workspace
    assert "手机" in worker.terminal("--list-devices")
    assert "PA1|" in worker.terminal("--connection-code")
    assert "执行电脑" in host.terminal("--list-devices")
    with switch(phone.namespace):
        with socket.socket() as sock:
            sock.settimeout(1)
            assert sock.connect_ex((PUBLIC, int(host.url.split(":")[-1].split("/")[0]))) != 0
    print(
        "PASS: CLI setup, one connection code, configure a model, join a second Linux device. No public UI.",
        flush=True,
    )
    dest = wait(lambda: phone.api("targets"))[0]
    members = phone.api("members", action="list")
    assert members["self_id"] != dest["id"]
    assert [m["device"]["id"] for m in members["peers"] if m["executor"]] == [dest["id"]]
    assert "Linux x86-64" in worker.terminal("--list-devices")
    assert "执行端" in host.terminal("--list-devices")
    if args.project:
        exercise=runpy.run_path(str(TOOLS / "linux" / "project_journey.py"))["exercise"]
        exercise(stack, host, phone, worker, Node(stack,80,root), Node(stack,90,root),
                 switch, ip, ENDPOINT)
        return
    space = phone.api("create", title="测试项目", kind="project")["id"]
    choice = phone.api("overview")["defaults"]
    phone.api(
        "send",
        input={"space": space, "text": "device mean", "request": str(uuid.uuid4()), "choice": choice},
    )

    def runs():
        return phone.api("thread", id=space)["runs"]

    run = wait(runs)[0]
    assert run["stage"] == "waiting" and not run["granted"]
    assert "边缘设备" in worker.terminal("--rename-device", "边缘设备\n", dest["id"])
    assert phone.api("targets")[0]["name"] == "边缘设备"
    phone.api("decide", id=run["ticket"]["id"], fingerprint=run["fingerprint"], decision="allow")
    wait(lambda: runs()[0]["stage"] == "completed")
    assert runs()[0]["output"].splitlines()[-1] == "77"
    print(
        "PASS: phone requests and approves a real isolated Python calculation. Worker reports 77.",
        flush=True,
    )
    host.stop()
    host.start()
    assert host.manage("status")["host"]["endpoint"] == ENDPOINT
    assert runs()[0]["output"].splitlines()[-1] == "77"
    member_id = dest["id"]
    phone.api("members", action="remove", id=member_id)
    try:
        worker.api("overview")
    except RuntimeError as error:
        assert "移除" in str(error)
    else:
        raise AssertionError("Revoked device could still read data")
    assert len(runs()) == 1
    assert "已移除本机" in worker.terminal("--remove-device", "y\n")
    assert not worker.manage("current")["pairing"]
    print("PASS: same public endpoint after restart, no duplicate work, revocation by peer.", flush=True)


with tempfile.TemporaryDirectory(prefix="pa-network-") as tmp, contextlib.ExitStack() as stack:
    folder = Path(tmp)
    folder.chmod(0o755)
    args.executable = Path(shutil.copyfile(args.executable, folder / "personal-agent"))
    args.executable.chmod(0o755)
    verify(stack, folder)
