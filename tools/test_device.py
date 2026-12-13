"""Start an isolated application process and communicate through its public local API."""
from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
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
