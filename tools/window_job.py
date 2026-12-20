"""One ephemeral, isolated window per worker. The service owns all permissions."""
import json
import os
from pathlib import Path
import signal
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import window_host as host
import window_web as web

if (HERE / "window_cdp.py").is_file():
    import window_cdp as cdp
else:
    # Same controller from source and in the allowlisted release.
    sys.path.insert(0, str(HERE.parent / "crates" / "runner" / "src"))
    import browser as cdp


def require(ok):
    if not ok:
        raise ValueError("Unexpected request")


def validate(req, kind):
    op = req["action"]
    if op == "start":
        require(kind in ("web", "html", "calc", "pad"))
        if kind == "web":
            web.address(req["url"])
        if kind == "html":
            require(isinstance(req["body"], str) and 0 < len(req["body"].encode()) <= 1048576)
    elif op in ("tap", "scroll"):
        require(all(type(req[k]) is int and 0 <= req[k] < 1100 for k in ("x", "y")))
        if op == "scroll":
            require(type(req["dy"]) is int and 0 < abs(req["dy"]) <= 700)
    elif op == "text":
        value = req["value"]
        require(kind != "web" and isinstance(value, str) and 0 < len(value) <= 512
                and not any(ord(c) < 32 or 127 <= ord(c) <= 159 for c in value))
        if kind == "calc":
            require(len(value) <= 64 and all(c in "0123456789.+-*/=()" for c in value))
    elif op == "key":
        require(kind != "web" and req["key"] in ("Enter", "Backspace", "Tab", "Escape"))
    elif op == "size":
        require(kind in ("web", "html") and type(req["wide"]) is bool)
    elif op == "extract":
        require(kind == "pad")
    else:
        require(op == "watch")


def environment(kind):
    if kind in ("web", "html"):
        return host.browser_command()
    return host.desktop_command(kind)


class Window:
    def __init__(self, kind):
        self.kind = kind
        self.browser = None
        self.desktop = None
        if kind in ("web", "html"):
            cls = web.website(cdp) if kind == "web" else cdp.Session
            self.browser = cls(environment(kind), profile="/tmp/profile")
        else:
            self.desktop = subprocess.Popen(environment(kind), stdin=subprocess.PIPE,
                                            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env={})

    def frame(self, req):
        if self.desktop:
            self.desktop.stdin.write((json.dumps(req) + "\n").encode())
            self.desktop.stdin.flush()
            return json.loads(self.desktop.stdout.readline(2600000))
        if req["action"] == "start":
            page = {"url": req["url"]} if self.kind == "web" else {"html": req["body"], "assets": {}}
            self.browser.start(page)
            req = {"action": "size", "wide": req.get("wide", True) is True}
        return self.browser.perform(req)

    def close(self):
        if self.browser:
            self.browser.close()
            self.browser.reader.close()
            self.browser.writer.close()
        if self.desktop:
            try:
                self.desktop.stdin.close()
                self.desktop.wait(timeout=1)
            except (OSError, subprocess.TimeoutExpired):
                self.desktop.kill()
                self.desktop.wait(timeout=2)
            self.desktop.stdout.close()


def check():
    for kind, label in (("html", "Chromium"), ("calc", "XCalc"), ("pad", "临时文稿")):
        view = None
        try:
            signal.alarm(24)
            view = Window(kind)
            result = view.frame(dict(action="start", kind=kind, body="<p>OK</p>"))
            require(result.get("image"))
            print(label, "已打开并取得画面")
        except Exception:
            reason = ("请指定解压后的 PA_CHROMIUM 和依赖" if kind == "html"
                      else "请检查 Xvfb、xdotool、x11-apps 和 python3-tk")
            print(label, "不可用。", reason, "请同时核对主机是否允许 bubblewrap 隔离。")
        finally:
            if view:
                view.close()
            signal.alarm(0)


def run():
    view = None
    kind = None
    try:
        while True:
            line = sys.stdin.buffer.readline(7200000)
            if not line:
                return
            req = json.loads(line)
            if req["action"] == "end":
                return
            if view is None:
                require(req["action"] == "start")
                kind = req["kind"]
            else:
                require(req["action"] != "start")
            validate(req, kind)
            signal.alarm(24)
            if view is None:
                view = Window(kind)
            result = view.frame(req)
            print(json.dumps(result, separators=(",", ":"), ensure_ascii=False), flush=True)
            signal.alarm(0)
    except Exception as problem:
        reason = "窗口无法继续，已停止。请检查主服务上的窗口组件。"
        if isinstance(problem, web.Rejected):
            reason = "无法打开网页。请使用可直连的公开 HTTPS 地址，检查域名解析或跨站跳转。"
        print(json.dumps(dict(error=reason)), flush=True)
    finally:
        if view:
            view.close()


if __name__ == "__main__":
    if sys.argv[1:] == ["--check"]:
        check()
    elif len(sys.argv) == 1:
        run()
