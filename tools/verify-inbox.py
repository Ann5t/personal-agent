"""Opt-in followed by the actual service startup job. No vendor or system clock changes."""
import argparse
import contextlib
import json
from pathlib import Path
import runpy
import sqlite3
import tempfile
import threading
import time
from urllib.parse import parse_qs
import uuid

from test_device import Device, wait

base = runpy.run_path(str(Path(__file__).with_name("test-provider.py")))
terms = "植物园 花期"
private = "我的周末私人行程和车票"
day = 86_400_000


class Search(base["Fixture"]):
    def do_POST(self):
        raw = self.rfile.read(int(self.headers["Content-Length"])).decode()
        if self.path == "/chat/completions":
            self.server.prompts.append(json.loads(raw))
            return self.data({"choices": [{"message": {"content": "开花了。"}, "finish_reason": "stop"}]})
        if self.path not in ("/first/search", "/second/search"):
            return self.data({}, 404)
        valid = parse_qs(raw) == {"q": [terms], "format": ["json"]}
        with self.server.lock:
            self.server.calls.append((self.path, valid))
            n = sum(1 for path, _ in self.server.calls if path == self.path)
        hits = [{"title": "已有消息", "url": "https://garden.example.org/intro", "content": "太阳花"}]
        if n > 1:
            if self.path == "/second/search":
                time.sleep(.25)
                hits.append({"title": "植物园 花期", "url": "https://garden.example.org/latest", "content": "牡丹花期"})
            hits.extend([{"title": "植物园", "url": "https://garden.example.org/other", "content": "大门"},
                         {"title": "植物园 花期 已过期", "url": "https://garden.example.org/expired", "content": "旧花展"}])
        self.data({"results": hits})


def exercise(root, exe, server):
    host, phone = [Device(root / n, exe) for n in ("owner", "reader")]
    with contextlib.ExitStack() as stack:
        for device in (host, phone):
            stack.callback(device.stop)
            device.start()
        host.manage("host", name="主设备", ip="127.0.0.1")
        phone.pair(host, "手机")
        url = f"http://127.0.0.1:{server.server_port}"

        def add(api, suffix="", models=None):
            return host.api("configure", input={"service": {"name": api + suffix, "api": api,
                    "endpoint": url + suffix, "models": models or []}, "key": ""})["id"]
        add("chat", models=[{"id": "qa"}])
        sources = [add("searxng", "/" + k) for k in ("first", "second")]
        choice = dict(phone.api("overview")["defaults"], web="multiple", sources=sources)
        sent = phone.api("send", input={"request": str(uuid.uuid4()), "text": private,
                         "choice": choice, "public_query": terms})
        wait(lambda: host.api("thread", id=sent["space"])["messages"][-1]["phase"] == "complete")
        assert len(server.calls) == 2 and len(server.prompts) == 1
        assert phone.api("check_inbox") == 0
        assert phone.api("inbox_signal") == {"latest": None}

        def edit(**changes):
            box = phone.api("inbox")
            value = dict(box["policy"], **changes)
            phone.api("set_inbox", policy=value, generation=box["generation"])

        edit(web=True, history=True, daily=3, quiet_start=0, quiet_end=0)
        assert len(server.calls) == 2
        print("PASS: no implicit calls before opt-in, mobile can enable a bounded follow-up")
        host.stop()
        with contextlib.closing(sqlite3.connect(host.home / "assistant.sqlite3")) as db:
            # Age one disposable conversation. Startup uses the regular scheduler and real clock.
            db.execute("UPDATE messages SET created=created-?", (day,))
            db.commit()
        host.start()
        wait(lambda: host.api("inbox")["notices"])
        box = phone.api("inbox")
        assert len(box["notices"]) == 1 and box["calls"] == 2 and box["failed"] == 0
        note = box["notices"][0]
        assert note["url"] == "https://garden.example.org/latest" and not note["seen"]
        assert len(server.calls) == 4 and all(ok for _, ok in server.calls) and len(server.prompts) == 1
        assert private not in json.dumps(box, ensure_ascii=False).replace(
            json.dumps(note["sources"], ensure_ascii=False), "[]")
        print("PASS: next-day startup queries only the approved phrase, slower relevant result wins")
        assert host.api("check_inbox") == 0
        assert phone.api("inbox_signal") == {"latest": note["id"]}
        hour = time.gmtime().tm_hour
        edit(quiet_start=(hour - 1) % 24, quiet_end=(hour + 2) % 24, offset_minutes=0)
        assert phone.api("inbox_signal") == {"latest": None}
        edit(quiet_start=0, quiet_end=0)
        assert phone.api("inbox_signal") == {"latest": note["id"]}
        phone.api("notice", id=note["id"], action="read")
        assert host.api("inbox_signal") == {"latest": None}
        print("PASS: quiet hours and reading on another device suppress the background signal")
        edit(web=False)
        host.stop()
        host.start()
        assert not phone.api("overview")["inbox"]["enabled"]
        assert phone.api("check_inbox") == 0 and len(server.calls) == 4
        assert len(server.prompts) == 1
        print("PASS: opt-out persists, no duplicate calls on restart, no extra model billing")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("executable", type=Path)
    provider = base["ThreadingHTTPServer"](("127.0.0.1", 0), Search)
    provider.prompts, provider.calls, provider.lock = [], [], threading.Lock()
    threading.Thread(target=provider.serve_forever, daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="pa-inbox-") as temp:
            exercise(Path(temp), parser.parse_args().executable, provider)
    finally:
        provider.shutdown()
        provider.server_close()
