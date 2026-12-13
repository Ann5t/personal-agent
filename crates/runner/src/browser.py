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


def launch(binary):
    arguments = [
        binary, "--headless=new", "--remote-debugging-pipe",
        "--user-data-dir=" + str(Path.cwd() / "profile"),
        "--no-first-run", "--no-default-browser-check", "--no-startup-window",
        "--disable-background-networking", "--disable-sync", "--disable-default-apps",
        "--disable-extensions", "--disable-component-update", "--disable-gpu",
        "--mute-audio", "--host-resolver-rules=MAP * ~NOTFOUND",
        "--proxy-bypass-list=<-loopback>", "--proxy-server=http://127.0.0.1:0",
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
    ]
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
    def __init__(self, binary):
        self.child, self.reader, self.writer = launch(binary)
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
            if self.first_load and params["request"]["url"] == ORIGIN and params["resourceType"] == "Document":
                self.first_load = False
                self.post("Fetch.fulfillRequest", requestId=key, responseCode=200,
                          responseHeaders=[dict(name=k, value=v) for k, v in HEADERS.items()],
                          body=base64.b64encode(self.html).decode())
                self.html = b""
            else:
                self.post("Fetch.failRequest", requestId=key, errorReason="BlockedByClient")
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

    def start(self, html):
        context = self.call("Target.createBrowserContext", disposeOnDetach=True)["browserContextId"]
        self.call("Browser.grantPermissions", permissions=[], browserContextId=context)
        self.call("Browser.setDownloadBehavior", behavior="deny", browserContextId=context)
        page = self.call("Target.createTarget", url="about:blank", browserContextId=context)
        self.session = self.call("Target.attachToTarget", targetId=page["targetId"], flatten=True)["sessionId"]
        self.call("Page.enable")
        self.call("Network.enable")
        self.call("Network.setBypassServiceWorker", bypass=True)
        self.call("Page.setInterceptFileChooserDialog", enabled=True)
        self.call("Fetch.enable", patterns=[dict(urlPattern="*")])
        self.resize(False)
        self.html = html.encode()
        self.loaded = False
        self.first_load = True
        result = self.call("Page.navigate", url=ORIGIN)
        if self.first_load or result.get("errorText"):
            raise IOError("Missing preview")
        while not self.loaded:
            self.event(self.read())
        self.call("Network.setBlockedURLs", urls=["*"])
        self.call("Network.emulateNetworkConditions", offline=True, latency=0, downloadThroughput=0, uploadThroughput=0)

    def resize(self, wide):
        self.viewport = (1100, 700) if wide else (360, 560)
        self.call("Emulation.setDeviceMetricsOverride", width=self.viewport[0], height=self.viewport[1],
                  deviceScaleFactor=1, mobile=False)

    def perform(self, action):
        kind = action["action"]
        width, height = self.viewport
        if kind == "start":
            self.start(action["html"])
        elif kind == "size":
            self.resize(action["wide"])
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
        return dict(width=width, height=height, overflow=metrics["width"] > width + 1, image=image)

    def close(self):
        try:
            self.post("Browser.close")
            self.child.wait(timeout=1.5)
        except (OSError, subprocess.TimeoutExpired):
            self.child.kill()
            self.child.wait(timeout=1.5)


if __name__ == "__main__":
    viewer = None
    try:
        for line in sys.stdin:
            command = json.loads(line)
            if command["action"] == "end":
                break
            if not viewer:
                viewer = Session(sys.argv[1])
            frame = viewer.perform(command)
            print(json.dumps(frame, separators=(",", ":")), flush=True)
    finally:
        if viewer:
            viewer.close()
