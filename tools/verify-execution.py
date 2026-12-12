"""Three actual processes: service, paired client and opt-in compute peer.
The model protocol is simulated on loopback. The execution and persistence are real.
"""
from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import contextlib
import json
import os
from pathlib import Path
import runpy
import sqlite3
import subprocess
import tempfile
import threading
import time
import urllib.error
import urllib.request
import uuid

parser = argparse.ArgumentParser()
parser.add_argument("executable", type=Path)
parser.add_argument("--api", choices=["chat", "responses", "deepseek"], default="chat")
args = parser.parse_args()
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
    def __init__(self, directory: Path):
        self.home = directory
        self.process = None
        self.workspace = ""

    def start(self):
        self.home.mkdir(exist_ok=True)
        ready = self.home / str(uuid.uuid4())
        self.process = subprocess.Popen([str(args.executable.resolve()), "--headless",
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


def exercise(base, provider):
    service, client, worker = [Device(base / name) for name in ["host", "client", "worker"]]
    with contextlib.ExitStack() as stack:
        for machine in [service, client, worker]:
            stack.callback(machine.stop)
            machine.start()
        service.manage("host", name="主服务", ip="127.0.0.1")
        endpoint = "http://127.0.0.1:%s/v1" % provider.server_port
        service.api("configure", input={"service": {"name": "隔离测试服务", "api": args.api,
                    "endpoint": endpoint, "models": [{"id": "qa"}]}})
        client.pair(service, "手机")
        worker.pair(service, "执行电脑")
        assert client.workspace == worker.workspace
        assert client.api("targets") == []
        status = worker.manage("executor", enabled=True, workspace=worker.workspace)
        assert status["executor"]["ready"]
        target = wait(lambda: client.api("targets"))[0]
        assert target["name"] == "执行电脑"
        print("PASS: two paired peers, only one opted-in executor", flush=True)
        space = client.api("create", kind="project", title="流量")["id"]
        choice = service.api("overview")["defaults"]

        def next_run(text):
            sent = client.api("send", input={"request": str(uuid.uuid4()), "space": space,
                                             "choice": choice, "text": text})

            def find():
                thread = service.api("thread", id=space)
                if thread["messages"][-1]["phase"] == "failed":
                    raise RuntimeError(thread["messages"][-1]["details"]["error"])
                return next((r for r in thread["runs"] if r["ticket"]["message"] == sent["answer"]), None)
            run = wait(find)
            assert run["stage"] == "waiting" and not run["granted"]
            return {"id": run["ticket"]["id"], "fingerprint": run["fingerprint"]}

        def latest():
            return service.api("thread", id=space)["runs"][-1]

        declined = next_run("device mean reject")
        client.api("decide", **declined, decision="skip")
        assert service.api("decide", **declined, decision="allow")["stage"] == "rejected"
        current = next_run("device mean")
        with ThreadPoolExecutor(2) as pool:
            list(pool.map(lambda who: who.api("decide", **current, decision="allow"), [client, service]))
        wait(lambda: "reading" in latest()["output"])
        client.stop()
        wait(lambda: latest()["stage"] == "completed")
        client.start()
        assert client.api("thread", id=space)["runs"][-1]["output"].splitlines()[-1] == "77"
        print("PASS: refusal, simultaneous approval, interim output and client restart", flush=True)
        current = next_run("device mean slow")
        client.api("decide", **current, decision="allow")
        wait(lambda: latest()["stage"] == "running")
        assert client.api("decide", **current, decision="stop")["stage"] == "stopping"
        wait(lambda: latest()["stage"] == "stopped")
        print("PASS: actual interrupted calculation", flush=True)

        current = next_run("device mean while disconnected")
        service.api("decide", **current, decision="allow")
        wait(lambda: "reading" in latest()["output"])
        service.stop()

        def persisted():
            with contextlib.closing(sqlite3.connect(worker.home / "assistant.sqlite3")) as db:
                return db.execute("SELECT state FROM receipts WHERE id=?", (current["id"],)).fetchone() == ("pending",)
        wait(persisted)
        service.start()
        wait(lambda: latest()["stage"] == "completed")
        assert latest()["output"].splitlines()[-1] == "77"
        with contextlib.closing(sqlite3.connect(worker.home / "assistant.sqlite3")) as db:
            assert db.execute("SELECT count(*) FROM receipts").fetchone()[0] == 3
        print("PASS: loss of hub, retained output, reconnect and no duplicate work", flush=True)
        worker.manage("switch", remote=False)
        assert not worker.manage("status")["executor"]["enabled"]
        wait(lambda: not client.api("targets"))
        print("PASS: no execution permission transfer on workspace change", flush=True)


fixture = runpy.run_path(str(Path(__file__).with_name("test-provider.py")))
provider = fixture["ThreadingHTTPServer"](("127.0.0.1", 0), fixture["Fixture"])
threading.Thread(target=provider.serve_forever, daemon=True).start()
try:
    with tempfile.TemporaryDirectory(prefix="pa-device-run-") as directory:
        exercise(Path(directory), provider)
finally:
    provider.shutdown()
    provider.server_close()
