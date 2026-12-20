"""Display one approved, self-contained page in a private browser.
This file is compiled into the desktop worker. Only the protocol on stdin
supplies user data. No page code is ever evaluated by the Python process.
"""
import base64
import json
import os
from pathlib import Path
import subprocess
import sys
import time
from urllib.parse import unquote

ORIGIN = "https://single-page.invalid/"
HEADERS = {
    "Content-Type": "text/html; charset=utf-8",
    "Cache-Control": "no-store",
    "Referrer-Policy": "no-referrer",
    "X-DNS-Prefetch-Control": "off",
    "X-Content-Type-Options": "nosniff",
    # No same-origin access, forms, modals, downloads, storage or popups.
    "Content-Security-Policy": (
        "sandbox allow-scripts; default-src 'none'; style-src 'unsafe-inline'; "
        "img-src data:; font-src data:; script-src 'unsafe-inline'; frame-ancestors 'none'; "
        "object-src 'none'; worker-src 'none'; connect-src 'none'; base-uri 'none'; form-action 'none'"
    ),
    "Permissions-Policy": (
        "geolocation=(), microphone=(), camera=(), payment=(), usb=(), serial=(), "
        "bluetooth=(), display-capture=(), clipboard-read=(), clipboard-write=(), "
        "fullscreen=(), idle-detection=(), local-fonts=(), web-share=(), hid=()"
    ),
}


def launch(binary, profile=None, port=0):
    arguments = [
        # A trusted Linux host may supply a fixed isolation prefix. Never
        # derive process arguments from a page, tool call or client message.
        *(binary if isinstance(binary, tuple) else (binary,)),
        "--headless=new", "--remote-debugging-pipe",
        "--user-data-dir=" + str(profile or Path.cwd() / "profile"),
        "--no-first-run", "--no-default-browser-check", "--no-startup-window",
        "--disable-background-networking", "--disable-sync", "--disable-default-apps",
        "--disable-extensions", "--disable-component-update", "--disable-gpu",
        "--mute-audio", "--host-resolver-rules=MAP * ~NOTFOUND" + (", EXCLUDE 127.0.0.1" if port else ""),
        "--proxy-bypass-list=<-loopback>", f"--proxy-server=http://127.0.0.1:{port}", "--disable-quic",
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
    ]
    if profile is not None:
        arguments.extend(["--disable-notifications",
                          "--disable-translate", "--disable-session-crashed-bubble",
                          "--disable-save-password-bubble", "--disable-default-apps"])
    extra = {}
    if os.name == "posix":
        # Reserve Chromium's pipe descriptors before allocating our own.
        while os.open(os.devnull, os.O_RDONLY) < 4:
            pass
    from_parent, to_child = os.pipe()
    from_child, to_parent = os.pipe()
    if os.name == "nt":
        import msvcrt
        inbound, outbound = (msvcrt.get_osfhandle(fd) for fd in (from_parent, to_parent))
        arguments.append(f"--remote-debugging-io-pipes={inbound},{outbound}")
        info = subprocess.STARTUPINFO()
        info.dwFlags |= subprocess.STARTF_USESHOWWINDOW
        info.wShowWindow = subprocess.SW_HIDE
        info.lpAttributeList = {"handle_list": [inbound, outbound]}
        for handle in (inbound, outbound):
            os.set_handle_inheritable(handle, True)
        extra.update(startupinfo=info, creationflags=subprocess.CREATE_NO_WINDOW)
    else:
        os.dup2(from_parent, 3)
        os.dup2(to_parent, 4)
        extra["pass_fds"] = (3, 4)
    devnull = subprocess.DEVNULL
    child = subprocess.Popen(arguments, stdin=devnull, stdout=devnull, stderr=devnull, **extra)
    os.close(from_parent)
    os.close(to_parent)
    if os.name == "posix":
        os.close(3)
        os.close(4)
    return child, os.fdopen(from_child, "rb", buffering=0), os.fdopen(to_child, "wb")


class Session:
    def __init__(self, binary, profile=None, port=0):
        self.child, self.reader, self.writer = launch(binary, profile, port)
        self.serial = 0
        self.buffer = bytearray()
        self.session = None
        self.first_load = False
        self.loaded = False
        self.html = b""
        self.viewport = (360, 560)

    def post(self, method, **params):
        self.serial += 1
        message = dict(id=self.serial, method=method, params=params)
        if self.session and not method.startswith(("Target.", "Browser.")):
            message["sessionId"] = self.session
        self.writer.write(json.dumps(message, separators=(",", ":")).encode() + b"\0")
        self.writer.flush()
        return self.serial

    def read(self):
        while b"\0" not in self.buffer:
            chunk = self.reader.read(65536)
            if not chunk or len(self.buffer) > 1600000:
                raise IOError("Browser stopped or oversized message")
            self.buffer.extend(chunk)
        part, _, self.buffer = self.buffer.partition(b"\0")
        return json.loads(part)

    def event(self, reply):
        if reply.get("sessionId") != self.session:
            return
        name = reply.get("method")
        params = reply.get("params", {})
        if name == "Fetch.requestPaused":
            key = params["requestId"]
            original = params["request"]["url"]
            headers = HEADERS.copy()
            body = None
            if self.first_load and original == ORIGIN and params["resourceType"] == "Document":
                self.first_load = False
                body = base64.b64encode(self.html).decode()
                self.html = b""
                if self.assets:
                    # Deliberately keep an opaque sandbox origin. Only approved
                    # in-memory GETs are fulfilled, including ES module imports.
                    headers["Content-Security-Policy"] = headers["Content-Security-Policy"].replace(
                        "'unsafe-inline';", "'unsafe-inline' " + ORIGIN + ";"
                    ).replace("data:;", "data: " + ORIGIN + ";")
            elif (original.startswith(ORIGIN) and params["request"]["method"] == "GET"
                    and params["resourceType"] in ("Script", "Stylesheet", "Font", "Image")):
                name = unquote(original[len(ORIGIN):].split("?", 1)[0].split("#", 1)[0])
                asset = self.assets.get(name)
                if asset:
                    headers["Content-Type"] = asset["mime"]
                    headers["Access-Control-Allow-Origin"] = "*"
                    body = asset["data"]
            if body is None:
                if params["resourceType"] in ("Script", "Stylesheet", "Font", "Image"):
                    self.issues += 1
                self.post("Fetch.failRequest", requestId=key, errorReason="BlockedByClient")
            else:
                self.post("Fetch.fulfillRequest", requestId=key, responseCode=200,
                          responseHeaders=[dict(name=k, value=v) for k, v in headers.items()],
                          body=body)
        elif name == "Runtime.exceptionThrown" or (
                name == "Runtime.consoleAPICalled" and params["type"] == "error"):
            self.issues += 1
        elif name == "Page.loadEventFired":
            self.loaded = True
        elif name == "Page.javascriptDialogOpening":
            self.post("Page.handleJavaScriptDialog", accept=False)

    def call(self, method, **params):
        seq = self.post(method, **params)
        while True:
            reply = self.read()
            self.event(reply)
            if reply.get("id") == seq:
                if "error" in reply:
                    raise IOError(method + " failed")
                return reply["result"]

    def new_tab(self):
        self.issues = 0
        context = self.call("Target.createBrowserContext", disposeOnDetach=True)["browserContextId"]
        self.call("Browser.grantPermissions", permissions=[], browserContextId=context)
        self.call("Browser.setDownloadBehavior", behavior="deny", browserContextId=context)
        target = self.call("Target.createTarget", url="about:blank", browserContextId=context)
        self.session = self.call("Target.attachToTarget", targetId=target["targetId"], flatten=True)["sessionId"]
        self.call("Page.enable")
        self.call("Network.enable")
        self.call("Runtime.enable")
        self.call("Network.setBypassServiceWorker", bypass=True)
        self.call("Page.setInterceptFileChooserDialog", enabled=True)
        self.call("Fetch.enable", patterns=[dict(urlPattern="*")])
        self.resize(False)

    def start(self, page):
        self.assets = page["assets"]
        self.new_tab()
        self.html = page["html"].encode()
        self.loaded = False
        self.first_load = True
        result = self.call("Page.navigate", url=ORIGIN)
        if self.first_load or result.get("errorText"):
            raise IOError("Missing preview")
        while not self.loaded:
            self.event(self.read())
        if not self.assets:
            self.call("Network.setBlockedURLs", urls=["*"])
        self.call("Network.emulateNetworkConditions", offline=True, latency=0, downloadThroughput=0, uploadThroughput=0)

    def resize(self, wide):
        self.viewport = (1100, 700) if wide else (360, 560)
        self.call("Emulation.setDeviceMetricsOverride", width=self.viewport[0], height=self.viewport[1],
                  deviceScaleFactor=1, mobile=False)

    def observe(self):
        # Only the dedicated offline runner calls this. A site with retained
        # login state does not expose any DOM text to this channel.
        frame = self.call("Page.getFrameTree")["frameTree"]["frame"]["id"]
        context = self.call("Page.createIsolatedWorld", frameId=frame,
                            worldName="Static preview")["executionContextId"]
        script = """(() => {
          const targets = [];
          for (const element of document.querySelectorAll('button,a[href],input,textarea,select,[role=button]')) {
            const box = element.getBoundingClientRect();
            const x = Math.floor(box.left + box.width / 2);
            const y = Math.floor(box.top + box.height / 2);
            if (box.width < 1 || box.height < 1 || x < 0 || x >= innerWidth || y < 0 || y >= innerHeight ||
                !element.contains(document.elementFromPoint(x, y))) continue;
            const label = element.getAttribute('aria-label') || element.getAttribute('placeholder') ||
                          element.innerText || element.tagName;
            targets.push([String(label).trim().slice(0,60), x, y]);
            if (targets.length == 32) break;
          }
          return {text: (document.body?.innerText || '').slice(0, 2400), targets};
        })()"""
        result = self.call("Runtime.evaluate", expression=script, contextId=context,
                           returnByValue=True, timeout=1300)
        return result["result"]["value"]

    def perform(self, action):
        kind = action["action"]
        width, height = self.viewport
        if kind == "start":
            self.start(action["page"])
        elif kind == "size":
            self.resize(action["wide"])
        elif kind == "text":
            value = action["value"]
            if not value or len(value) > 512 or any(ord(ch) < 32 or 127 <= ord(ch) <= 159 for ch in value):
                raise ValueError("Invalid test text")
            self.call("Input.insertText", text=value)
        elif kind == "key":
            key = action["key"]
            code = {"Enter":13, "Backspace":8, "Tab":9, "Escape":27}[key]
            args = dict(key=key, code=key, windowsVirtualKeyCode=code)
            self.call("Input.dispatchKeyEvent", type="keyDown", text="\r" if key=="Enter" else "", **args)
            self.call("Input.dispatchKeyEvent", type="keyUp", **args)
        elif kind in ("tap", "scroll"):
            x, y = action["x"], action["y"]
            if not (0 <= x < width and 0 <= y < height):
                raise ValueError("Outside viewport")
            if kind == "tap":
                for event in ("mousePressed", "mouseReleased"):
                    self.call("Input.dispatchMouseEvent", type=event, x=x, y=y, button="left", clickCount=1)
            else:
                dy = action["dy"]
                if not -700 <= dy <= 700:
                    raise ValueError("Invalid distance")
                self.call("Input.dispatchMouseEvent", type="mouseWheel", x=x, y=y, deltaX=0, deltaY=dy)
        elif kind != "watch":
            raise ValueError("Unknown operation")
        if kind != "watch":
            time.sleep(0.085)
        width, height = self.viewport
        metrics = self.call("Page.getLayoutMetrics")["cssContentSize"]
        image = self.call("Page.captureScreenshot", format="jpeg", quality=75, fromSurface=True,
                          captureBeyondViewport=False)["data"]
        if len(image) > 920000:
            raise IOError("Oversized frame")
        return dict(width=width, height=height, issues=min(65535, self.issues), overflow=metrics["width"] > width + 1, image=image)

    def close(self):
        try:
            self.post("Browser.close")
            self.child.wait(timeout=1.5)
        except (OSError, subprocess.TimeoutExpired):
            self.child.kill()
            self.child.wait(timeout=1.5)


if __name__ == "__main__" and len(sys.argv) == 2:
    viewer = None
    try:
        for line in sys.stdin:
            command = json.loads(line)
            if command["action"] == "end":
                break
            if not viewer:
                viewer = Session(sys.argv[1])
            frame = viewer.observe() if command["action"] == "observe" else viewer.perform(command)
            print(json.dumps(frame, separators=(",", ":")), flush=True)
    finally:
        if viewer:
            viewer.close()
