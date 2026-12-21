"""Local development transport. Never replay a side effect after losing an ACK."""
import json
import os
import queue
import sqlite3
import subprocess
import threading
import time
import uuid
from pathlib import Path


PREVIEW = Path(__file__).with_name("preview-version").read_text("ascii").strip()


def send(pipe, event):
    pipe.write(json.dumps(event, ensure_ascii=False).encode() + b"\n")
    pipe.flush()


def receive(pipe, inbox, source):
    try:
        for raw in pipe:
            inbox.put((source, json.loads(raw)))
    except (OSError, ValueError):
        pass
    finally:
        inbox.put((source, None))


class Cache:
    def __init__(self, profile, *, resume=False):
        profile.mkdir(mode=0o700, parents=True, exist_ok=True)
        self.db = sqlite3.connect(profile / "cache.sqlite3", isolation_level=None)
        self.db.execute("CREATE TABLE IF NOT EXISTS cache(k TEXT PRIMARY KEY,v TEXT)")
        self.device = self.get("device") or uuid.uuid4().hex
        self.put("device", self.device)
        self.resume = resume
        self.project, self.room = (self.get("location") or (0, 0)) if resume else (0, 0)

    def get(self, key):
        row = self.db.execute("SELECT v FROM cache WHERE k=?", (key,)).fetchone()
        return json.loads(row[0]) if row else None

    def put(self, key, value):
        self.db.execute("INSERT OR REPLACE INTO cache VALUES(?,?)", (key, json.dumps(value, ensure_ascii=False)))

    def slot(self):
        return f"{self.project}/{self.room}"

    def outgoing(self, v):
        op = v["op"]
        if op == "draft":
            self.put("draft" + self.slot(), v["text"])
        elif op == "bookmark":
            if v.get("id") == self.room:
                self.put("reading" + self.slot(), dict(bookmark=v["offset"], anchor=v.get("anchor", ""), ratio=v.get("ratio", 0)))
        elif op in ("send", "queue", "steer"):
            v["key"] = uuid.uuid4().hex
            self.put("pending", [v["key"], self.slot(), v["text"]])
            self.put("draft" + self.slot(), v["text"])

    def incoming(self, v):
        event = v["event"]
        if event == "accepted":
            pending = self.get("pending")
            if pending and pending[0] == v["key"]:
                draft = "draft" + pending[1]
                if self.get(draft) == pending[2]:
                    v["submitted"] = pending[2]
                    self.put(draft, "")
                else:
                    v["preserve"] = True
                self.put("pending", None)
            else:
                v["preserve"] = True
        elif event == "history":
            self.project, self.room = v["project"], v["active"]
            if self.resume:
                self.put("location", [self.project, self.room])
            self.put("history" + self.slot(), v)
            v["draft"] = self.get("draft" + self.slot()) or ""
            self.put("reading" + self.slot(), None)
        elif event == "index":
            self.put("index" + str(self.project), v)
        elif event == "library":
            self.put("projects", v["projects"])

    def attach(self):
        pending = self.get("pending")
        return dict(op="attach", device=self.device, id=self.room, project=self.project,
                    pending=pending[0] if pending else None)

    def offline(self, ui, project, room):
        self.project, self.room = project, room
        history = self.get("history" + self.slot())
        if not history:
            history = dict(event="history", active=room, project=project, turns=[], writable=True)
        history.pop("reattach", None)
        history.update(draft=self.get("draft" + self.slot()) or "", refresh=False)
        history.update(self.get("reading" + self.slot()) or {})
        send(ui, history)
        index = self.get("index" + str(project)) or dict(event="index", rooms=[])
        send(ui, dict(index, active=room))
        send(ui, dict(event="library", projects=self.get("projects") or [], project=project, files=[]))
        send(ui, dict(event="offline"))


class Player:
    def __init__(self):
        self.request = 0
        self.path = None
        self.until = 0

    def stop(self):
        self.request += 1
        if self.path:
            import winsound
            winsound.PlaySound(None, 0)
            self.path.unlink(missing_ok=True)
            self.path = None

    def play(self, data):
        import base64
        import tempfile
        import wave
        from pathlib import Path
        if os.name != "nt" or not data:
            return False
        import winsound
        try:
            with tempfile.NamedTemporaryFile(suffix=".wav", delete=False) as tmp:
                self.path = Path(tmp.name)
                tmp.write(base64.b64decode(data, validate=True))
            with wave.open(str(self.path)) as f:
                duration = f.getnframes()/f.getframerate()
            winsound.PlaySound(str(self.path), winsound.SND_FILENAME | winsound.SND_ASYNC | winsound.SND_NODEFAULT)
            self.until = time.monotonic() + duration + .2
            return True
        except (ValueError, RuntimeError, OSError, wave.Error, EOFError):
            self.stop()
            return False


def connect(cmd, ui, profile, env):
    client = subprocess.Popen([ui, "--stdio"], env={k:v for k,v in os.environ.items() if k.upper() != "MINERU_TOKEN"}, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    return serve_client(cmd, client, profile, env, resume=True)


def serve_client(cmd, client, profile, env, *, resume=False, heartbeat=False):
    player = Player()
    cache = Cache(profile, resume=resume)
    inbox = queue.Queue(maxsize=256)
    threading.Thread(target=receive, args=(client.stdout, inbox, client), daemon=True).start()
    link = None
    pulse = time.monotonic()
    rejected = False
    retry = 0
    hello_deadline = None
    ready = False

    def disconnect():
        nonlocal link, ready, retry, hello_deadline
        hello_deadline = None
        player.stop()
        if link:
            try:
                link.stdin.close()
            except OSError:
                pass
            if link.poll() is None:
                link.terminate()
            link.wait()
            link = None
        ready = False
        retry = time.monotonic() + 1

    try:
        if not heartbeat and not cache.get("revoked"):
            cache.offline(client.stdin, cache.project, cache.room)
        while True:
            if heartbeat and time.monotonic() - pulse >= 6:
                send(client.stdin, dict(event="ping"))
                pulse = time.monotonic()
            if player.path and time.monotonic() >= player.until:
                player.stop()
                send(client.stdin, dict(event="playing", text=""))
            if hello_deadline is not None and time.monotonic() >= hello_deadline:
                disconnect()
                send(client.stdin, dict(event="offline"))
            if not link and time.monotonic() >= retry:
                try:
                    link = subprocess.Popen(cmd, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
                    threading.Thread(target=receive, args=(link.stdout, inbox, link), daemon=True).start()
                    hello_deadline = time.monotonic() + 25
                except OSError:
                    disconnect()
            try:
                source, v = inbox.get(timeout=0.5)
            except queue.Empty:
                continue
            if source is client:
                if v is None:
                    break
                if v.get("op") in ("attach", "--devices", "--revoke", "--restore-device"):
                    continue
                if rejected or cache.get("revoked") or (heartbeat and not ready):
                    continue
                if v["op"] == "pong":
                    continue
                if v["op"] in ("listen", "stop_audio", "preview", "project", "open"):
                    player.stop()
                    if v["op"] == "stop_audio":
                        continue
                    if v["op"] == "listen":
                        v["request"] = player.request
                if ready or v["op"] in ("draft", "bookmark"):
                    cache.outgoing(v)
                if v["op"] == "draft":
                    continue
                if not ready:
                    if link and v["op"] in ("open", "project"):
                        disconnect()
                    if v["op"] == "open":
                        cache.offline(client.stdin, cache.project, v["id"])
                    elif v["op"] == "project" and v["id"] >= 0:
                        cache.offline(client.stdin, v["id"], 0)
                    elif v["op"] != "bookmark":
                        send(client.stdin, dict(event="offline"))
                    continue
                try:
                    send(link.stdin, v)
                except OSError:
                    disconnect()
                    send(client.stdin, dict(event="offline"))
            elif source is link:
                if v is None:
                    disconnect()
                    send(client.stdin, dict(event="offline"))
                    continue
                if hello_deadline is not None:
                    if v != {"event": "preview", "version": PREVIEW}:
                        disconnect()
                        retry = time.monotonic() + 15
                        send(client.stdin, dict(event="offline"))
                        send(client.stdin, dict(event="notice", text=f"两端版本不同。请使用 {PREVIEW}，草稿留在本机。"))
                    else:
                        hello_deadline = None
                        try:
                            send(link.stdin, dict(cache.attach(), client="android" if heartbeat else "desktop"))
                        except OSError:
                            disconnect()
                            send(client.stdin, dict(event="offline"))
                    continue
                if v["event"] == "revoked":
                    rejected = True
                    cache.put("revoked", True)
                    send(client.stdin, v)
                    disconnect()
                    retry = time.monotonic() + 5
                    continue
                if v["event"] == "history":
                    if rejected or cache.get("revoked"):
                        rejected = False
                        cache.put("revoked", False)
                if v["event"] == "clip":
                    if v["request"] == player.request:
                        ok = player.play(v.get("data"))
                        send(client.stdin, dict(event="playing", text="正在回听" if ok else "回听失败，请检查原音和播放设备"))
                    continue
                if not ready and v["event"] == "history":
                    v["reattach"] = True
                cache.incoming(v)
                if v["event"] == "ready":
                    ready = True
                    v["uncertain"] = bool(cache.get("pending"))
                send(client.stdin, v)
    except BrokenPipeError:
        pass
    finally:
        disconnect()
        cache.db.close()
        client.stdin.close()
    return client.wait()
