"""Start an isolated application process and communicate through its public local API."""
from __future__ import annotations

from contextlib import ExitStack
import json
import os
from pathlib import Path
import socket
import ssl
import struct
import subprocess
import sys
import tempfile
import unittest
import time
import urllib.error
import urllib.request
import uuid


opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def wait(check, timeout=20):
    start = time.monotonic()
    while time.monotonic() - start < timeout:
        value = check()
        if value:
            return value
        time.sleep(.10)
    raise RuntimeError("timed out: " + check.__name__)


class Device:
    def __init__(self, directory: Path, executable: Path, *, runner: Path | None = None):
        self.runner = [str(runner.resolve())] if runner else []
        self.executable = executable
        self.home = directory
        self.process = None
        self.workspace = ""

    def start(self):
        self.home.mkdir(exist_ok=True)
        ready = self.home / str(uuid.uuid4())
        self.process = subprocess.Popen([*self.runner, str(self.executable.resolve()), "--headless",
                                         "--data-dir", str(self.home), "--ready-file", str(ready)],
                                        creationflags=subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0)
        wait(lambda: ready.exists() and ready.stat().st_size > 50)
        self.url, self.token = ready.read_text().split("#")
        return self

    def stop(self):
        if self.process and self.process.poll() is None:
            self.process.terminate()
            self.process.wait(timeout=15)

    def request(self, url, body):
        req = urllib.request.Request(self.url + url, json.dumps(body).encode(), {
            "Content-Type": "application/json", "Authorization": "Bearer " + self.token,
            "x-workspace": self.workspace,
        })
        try:
            with opener.open(req, timeout=40) as resp:
                return json.load(resp)
        except urllib.error.HTTPError as e:
            raise RuntimeError((body["op"], e.code, e.read(500).decode())) from None

    def api(self, op, **data):
        return self.request("api", dict(op=op, **data))

    def manage(self, op, **data):
        return self.request("api/devices", dict(op=op, **data))

    def pair(self, host, name):
        code = host.manage("invite")["code"]
        mine = self.manage("join", code=code, name=name)["waiting"]
        other = host.manage("status")["host"]["pending"]
        assert other["digits"] == mine["digits"]
        host.manage("approve", id=other["device"]["id"], allow=True)
        self.workspace = self.manage("poll")["active"]["id"]

@unittest.skipUnless(sys.platform.startswith("linux") and os.getenv("PA_TEST_NATIVE_EXECUTOR"),
                     "set PA_TEST_NATIVE_EXECUTOR to a Linux agent-chat-service binary with bubblewrap")
class PairedWorker(unittest.TestCase):
    """Two isolated installations can be tested without a model or an account."""

    def test_same_label_revocation_and_recovery(self):
        binary = Path(os.environ["PA_TEST_NATIVE_EXECUTOR"]).resolve(strict=True)
        with ExitStack() as stack:
            folder = Path(stack.enter_context(tempfile.TemporaryDirectory()))
            data = folder / "service"
            data.mkdir()
            env = dict(HOME=str(folder), CODEX_HOME=str(folder), PATH=str(folder),
                       LANG="C.UTF-8", TMPDIR=str(folder))
            with socket.socket() as port:
                port.bind(("127.0.0.1", 0))
                addr = "127.0.0.1:" + str(port.getsockname()[1])

            def launch(*args, invite=b""):
                proc = stack.enter_context(subprocess.Popen(
                    [binary, *args], cwd=folder, env=env,
                    stdin=subprocess.PIPE, stdout=subprocess.DEVNULL))
                stack.callback(lambda: proc.poll() is None and proc.terminate())
                proc.stdin.write(invite)
                proc.stdin.close()
                return proc

            server = launch("--listen", data, addr)
            wait(lambda: server.poll() is not None or (data / "owner.addr").exists())
            self.assertIsNone(server.poll())
            # Only a paired client may open device settings. Use an actual
            # single-use invitation, pinned to this temporary server's certificate.
            invite = subprocess.check_output([binary, "--invite", data, addr],
                                             cwd=folder, env=env, timeout=15).decode().split()[-1]
            plain = stack.enter_context(socket.create_connection(("127.0.0.1", int(addr.split(":")[1])), 12))
            with plain.makefile("rb", buffering=0) as raw:
                def read(size):
                    buf = b""
                    while len(buf) < size:
                        part = raw.read(size - len(buf))
                        self.assertTrue(part)
                        buf += part
                    return buf
                cert = (data / "server.der").read_bytes()
                self.assertEqual(struct.unpack(">I", read(4))[0], len(cert))
                self.assertEqual(read(len(cert)), cert)
            tls = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
            version = subprocess.check_output([binary, "--version"], env=env, text=True).strip()
            tls.set_alpn_protocols(["personal-agent/" + version])
            tls.load_verify_locations(cadata=cert)
            sock = stack.enter_context(tls.wrap_socket(plain, server_hostname="personal-agent.local"))
            login = json.dumps(dict(invite=invite, token=uuid.uuid4().hex + uuid.uuid4().hex)).encode()
            sock.sendall(struct.pack(">H", len(login)) + login)
            self.assertEqual(sock.recv(1), b"\x01")
            stream = stack.enter_context(sock.makefile("rb"))
            self.assertEqual(stream.read(2), b"\0\0")

            def command(**values):
                sock.sendall(json.dumps(values).encode() + b"\n")

            def receive(event):
                for line in stream:
                    msg = json.loads(line)
                    if msg.get("event") == event:
                        return msg
                    self.assertNotIn(msg.get("event"), ("error", "fatal", "peer_error"))
                self.fail("Disconnected")

            def inventory():
                command(op="executors")
                return receive("executors")["executors"]

            command(op="attach", platform="linux", id=0)
            command(op="peers", action="watch")
            self.assertEqual(inventory(), [])
            workers = []
            for index in range(2):
                invite = subprocess.check_output([binary, "--invite-executor", data, addr],
                                                 cwd=folder, env=env, timeout=15)
                workers.append(launch("--executor", folder / str(index), "同名设备", invite=invite))

            def live():
                cards = inventory()
                return cards if len(cards) == 2 and all(x["available"] for x in cards) else None

            a, b = wait(live)
            self.assertEqual(a["name"], b["name"])
            self.assertNotEqual(a["selection"], b["selection"])
            self.assertNotIn("ticket", json.dumps(a))
            self.assertTrue(a["sandbox"] and a["python"].startswith("3."))

            def settings():
                command(op="peers", action="watch")
                peers = {item["id"]: item for item in receive("peers")["items"] if item["executor"]}
                return peers if len(peers) == 2 else None

            peers = wait(settings)
            reviewed = peers[a["id"]]["stamp"]
            self.assertEqual(a["selection"], f'{a["id"]}.{reviewed}')
            self.assertIsNone(peers[a["id"]]["automatic"])

            def rejected(**fields):
                command(op="peers", action="allow_auto", peer=a["id"], **fields)
                self.assertEqual(receive("peer_error")["reason"], "executor_changed")
                self.assertFalse(any(row["automatic"] for row in inventory()))

            rejected()
            rejected(stamp=peers[b["id"]]["stamp"])
            command(op="peers", action="allow_auto", peer=a["id"], stamp=reviewed)
            wait(lambda: inventory()[0]["automatic"])
            command(op="peers", action="stop_auto", peer=a["id"])
            wait(lambda: not inventory()[0]["automatic"])
            command(op="peers", action="disable", peer=a["id"])
            wait(lambda: inventory()[0]["disabled"])
            old, current = inventory()
            self.assertIsNone(old["selection"])
            self.assertFalse(old["available"])
            self.assertEqual(current["selection"], b["selection"])
            command(op="peers", action="enable", peer=a["id"])
            restored, other = wait(live)
            self.assertNotEqual(restored["selection"], a["selection"])
            self.assertEqual(other["selection"], b["selection"])
            rejected(stamp=reviewed)

            workers[0].terminate()
            workers[0].wait(timeout=10)
            wait(lambda: sum(x["available"] for x in inventory()) == 1)
            profile = folder / "0" / "executor.json"
            original = profile.read_bytes()
            for stale in (None, "other-preview"):
                saved = json.loads(original)
                if stale:
                    saved["preview"] = stale
                else:
                    del saved["preview"]
                copied = folder / ("foreign" if stale else "untagged")
                copied.mkdir()
                record = copied / "executor.json"
                record.write_text(json.dumps(saved))
                before = record.read_bytes()
                result = subprocess.run([binary, "--executor", copied], cwd=folder, env=env,
                                        text=True, capture_output=True, timeout=15)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("重新配对", result.stderr)
                self.assertEqual(record.read_bytes(), before)
            launch("--executor", profile.parent)
            self.assertEqual({x["id"] for x in wait(live)}, {a["id"], b["id"]})
