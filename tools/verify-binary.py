"""Exercise the packaged executable with isolated temporary data. No external traffic."""
from __future__ import annotations

import argparse
import base64
import contextlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time
import urllib.error
import urllib.request

parser = argparse.ArgumentParser()
parser.add_argument("--runner", nargs="*")
parser.add_argument("--previous", type=Path)
parser.add_argument("--version", required=True)
parser.add_argument("executable", type=Path)
args = parser.parse_args()
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))


@contextlib.contextmanager
def launch(exe: Path, home: Path, index: int):
    ready = home / f"boot-{index}"
    cmd = [*(args.runner or []), str(exe.resolve()), "--headless", "--data-dir", str(home),
           "--ready-file", str(ready)]
    flags = subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0
    process = subprocess.Popen(cmd, creationflags=flags)
    try:
        for _ in range(500):
            if process.poll() is not None:
                raise RuntimeError(f"program exited early ({process.returncode})")
            if ready.exists() and ready.stat().st_size > 45:
                break
            time.sleep(0.05)
        url, token = ready.read_text().split("#")
        assert url.startswith("http://127.0.0.1:") and len(token) >= 60
        assert os.name == "nt" or (ready.stat().st_mode & 0o077) == 0
        with opener.open(url, timeout=30) as r:
            page = r.read()
            assert b'<div id="root">' in page
            assert "frame-ancestors 'none'" in r.headers["Content-Security-Policy"]
        for name in re.findall(b'"/(assets/[^"]+)"', page):
            assert len(opener.open(url + name.decode(), timeout=30).read()) > 100
        try:
            opener.open(url + "api", data=b"{}", timeout=10)
        except urllib.error.HTTPError as e:
            assert e.code == 401
        else:
            raise RuntimeError("unauthenticated access")

        def api(op, **fields):
            raw = json.dumps({"op": op, **fields}, ensure_ascii=False).encode()
            req = urllib.request.Request(url + "api", raw, {
                "Content-Type": "application/json", "Authorization": "Bearer " + token,
            })
            with opener.open(req, timeout=40) as resp:
                return json.load(resp)

        yield api
    finally:
        if process.poll() is None:
            process.terminate()
        process.wait(timeout=15)


with tempfile.TemporaryDirectory(prefix="pa-binary-") as folder:
    directory = Path(folder)
    original = base64.b64encode("下午两点集合".encode()).decode()
    file = {"name": "集合通知.txt", "mime": "text/plain", "data": original, "shared": True}
    with launch(args.previous or args.executable, directory, 1) as call:
        first = call("overview")
        assert not first["spaces"] and not first["services"]
        project = call("create", kind="project", title="测试简便安装")
        result = call("upload", space=project["id"], files=[file])[0]
        configured = call("configure", input={"service": {
            "name": "测试服务", "api": "chat", "endpoint": "https://example.invalid/v1",
            "models": [{"id": "test-only"}]}, "key": "inert-test-credential"})
        call("save_draft", space=project["id"], draft={"request": "version-upgrade-draft", "text": "接着写"},
             uploads=[file])
    with launch(args.executable, directory, 2) as call:
        info = call("overview")
        assert info["version"] == args.version
        assert info["services"][0]["id"] == configured["id"] and info["services"][0]["has_key"]
        assert "inert-test-credential" not in json.dumps(info)
        assert info["spaces"][0]["id"] == project["id"]
        assert call("content", id=result["id"], download=True)["data"] == original
        restored = call("draft", space=project["id"])
        assert restored["text"] == "接着写" and restored["uploads"][0]["data"] == original
        assert call("search", query="下午")[0]["target"] == result["id"]
        print(info["platform"], info["architecture"], first["version"], "->", info["version"], "PASS")
