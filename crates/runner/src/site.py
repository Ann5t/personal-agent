"""Persistent site controller, concatenated after the common pipe transport.
The local gateway accepts authenticated HTTPS CONNECT only. No model script,
password getter, cookies, navigation history, downloads or filesystem API.
"""
from urllib.parse import urlsplit


def public(url):
    try:
        p = urlsplit(url)
        host = (p.hostname or "").lower()
        return (p.scheme == "https" and (p.port is None or p.port == 443) and
                not p.username and not p.password and "." in host and host.isascii() and
                all(c in ".-" or c.isalnum() for c in host) and
                not host.endswith((".local", ".internal", ".localhost", ".home", ".localdomain")))
    except ValueError:
        return False


KEYS = {
    "Backspace": 8, "Tab": 9, "Enter": 13, "Escape": 27, "Space": 32,
    "PageUp": 33, "PageDown": 34, "End": 35, "Home": 36, "ArrowLeft": 37,
    "ArrowUp": 38, "ArrowRight": 39, "ArrowDown": 40, "Delete": 46, "SelectAll": 65,
}


class SiteSession(Session):
    def __init__(self, binary, command):
        super().__init__(binary, command["profile"], command["port"])
        self.passcode = command["pass"]
        self.pending_note = ""
        self.password = True
        self.site = ""
        self.call("Browser.grantPermissions", permissions=[])
        self.call("Browser.setDownloadBehavior", behavior="deny")
        self.target = self.call("Target.createTarget", url="about:blank")["targetId"]
        self.session = self.call("Target.attachToTarget", targetId=self.target, flatten=True)["sessionId"]
        self.call("Target.setDiscoverTargets", discover=True)
        self.call("Page.enable")
        self.call("Page.setInterceptFileChooserDialog", enabled=True)
        self.call("Network.enable")
        self.call("Network.setBypassServiceWorker", bypass=True)
        self.call("Network.setBlockedURLs", urls=["file:*", "filesystem:*", "http:*", "ftp:*",
                                                   "chrome:*", "edge:*", "devtools:*", "chrome-extension:*"])
        self.call("Fetch.enable", patterns=[dict(urlPattern="*")], handleAuthRequests=True)
        self.resize(True)

    def event(self, reply):
        name = reply.get("method")
        params = reply.get("params", {})
        if name == "Target.targetCreated":
            t = params["targetInfo"]
            if t["type"] == "page" and t["targetId"] != self.target:
                self.post("Target.closeTarget", targetId=t["targetId"])
                self.pending_note = "已阻止新窗口，请在当前页打开链接。"
            return
        if reply.get("sessionId") != self.session:
            return
        if name == "Fetch.authRequired":
            answer = dict(response="CancelAuth")
            if params["authChallenge"]["source"] == "Proxy":
                answer = dict(response="ProvideCredentials", username="window", password=self.passcode)
            self.post("Fetch.continueWithAuth", requestId=params["requestId"], authChallengeResponse=answer)
        elif name == "Fetch.requestPaused":
            key = params["requestId"]
            url = params["request"]["url"]
            if public(url):
                self.post("Fetch.continueRequest", requestId=key)
            else:
                self.post("Fetch.failRequest", requestId=key, errorReason="BlockedByClient")
                if params.get("resourceType") == "Document":
                    self.pending_note = "仅允许打开公开 HTTPS 站点。"
        elif name == "Page.javascriptDialogOpening":
            self.post("Page.handleJavaScriptDialog", accept=False)
            self.pending_note = "外部页面请求弹窗，已取消。"
        elif name == "Page.fileChooserOpened":
            self.pending_note = "窗口无法读取这台设备的个人文件。"
        elif name == "Page.loadEventFired":
            self.loaded = True

    def pointer(self, cmd):
        x, y = cmd["x"], cmd["y"]
        def send(kind, **kw):
            self.call("Input.dispatchMouseEvent", type=kind, **kw)
        kind = cmd["action"]
        send("mouseMoved", x=x, y=y)
        if kind == "move":
            return
        if kind == "scroll":
            send("mouseWheel", x=x, y=y, deltaX=0, deltaY=cmd["dy"])
            return
        button = "right" if cmd.get("right") else "left"
        for count in range(1, 3 if cmd.get("double") else 2):
            send("mousePressed", x=x, y=y, button=button, clickCount=count)
            if kind == "drag":
                for i in range(1, 9):
                    send("mouseMoved", x=x+(cmd["to_x"]-x)*i/8, y=y+(cmd["to_y"]-y)*i/8,
                         button="left", buttons=1)
                    time.sleep(0.012)
                x, y = cmd["to_x"], cmd["to_y"]
            send("mouseReleased", x=x, y=y, button=button, clickCount=count)

    def action(self, cmd):
        kind = cmd["action"]
        if kind in ("launch", "refresh"):
            return
        if kind == "open" and public(cmd["url"]):
            self.pending_note = ""
            result = self.call("Page.navigate", url=cmd["url"])
            if result.get("errorText"):
                self.pending_note = "网页没有打开，请核对网址、执行端的网络和网站证书。"
        elif kind == "back":
            history = self.call("Page.getNavigationHistory")
            if history["currentIndex"] > 0:
                item = history["entries"][history["currentIndex"]-1]
                if public(item["url"]):
                    self.call("Page.navigateToHistoryEntry", entryId=item["id"])
        elif kind == "reload":
            self.call("Page.reload")
        elif kind in ("click","move","scroll","drag"):
            self.pointer(cmd)
        elif kind == "type":
            self.call("Input.insertText", text=cmd["text"])
        elif kind == "key":
            k = cmd["key"]
            options = dict(windowsVirtualKeyCode=KEYS[k],key={"Space":" ", "SelectAll":"a"}.get(k,k),
                           code="KeyA" if k=="SelectAll" else k,modifiers=2 if k=="SelectAll" else 0)
            self.call("Input.dispatchKeyEvent",type="keyDown", **options)
            self.call("Input.dispatchKeyEvent",type="keyUp", **options)
        elif kind == "size":
            self.resize(cmd["wide"])
        else:
            raise ValueError("Unknown command")
        time.sleep(0.09)

    def privacy(self):
        # Only inspect field *types*. No values, cookies, scripts from a
        # provider or text from the page enter the control channel.
        try:
            tree = self.call("Page.getFrameTree")["frameTree"]
            root = tree["frame"]
            url = root["url"]
            if url == "about:blank":
                return False, "", root.get("loaderId", "")
            if not public(url):
                return True, "", None
            origin = urlsplit(url).hostname
            frames, count = [tree], 0
            while frames:
                part = frames.pop()
                frames.extend(part.get("childFrames", ()))
                count += 1
                if count > 32:
                    return True, origin, None
                context = self.call("Page.createIsolatedWorld", frameId=part["frame"]["id"],
                                    worldName="privacy-check")["executionContextId"]
                check = self.call("Runtime.evaluate", contextId=context, expression="""
                   (() => {
                      const selector='input[type=password i],input[autocomplete*=one-time-code i],input[autocomplete*=cc- i],input[autocomplete*=password i]';
                      for(let root=document; root; root=root.activeElement?.shadowRoot){
                          if(root.querySelector(selector))return true;
                          const el=root.activeElement;
                          if(el?.tagName==='IFRAME' && !el.contentDocument)return true;
                      }
                      return false;
                   })()""",returnByValue=True)
                if check["result"].get("value") is not False:
                    return True, origin, None
            return False, origin, root["loaderId"]
        except (KeyError, IOError, ValueError):
            return True, "", None

    def snapshot(self):
        before = self.privacy()
        image = None
        for quality in (76,49):
            image = self.call("Page.captureScreenshot",format="jpeg",quality=quality,fromSurface=True,
                              captureBeyondViewport=False)["data"]
            if len(image) < 1300000:
                break
        if not image or len(image)>1300000:
            raise IOError("Invalid frame")
        after = self.privacy()
        sensitive = before[0] or after[0] or before != after
        site = after[1] or ""
        note, self.pending_note = self.pending_note, ""
        return dict(width=self.viewport[0],height=self.viewport[1],site=site,private=sensitive,
                    image=image,note=note)


if __name__=="__main__" and len(sys.argv)==3:
    viewer=None
    try:
        for line in sys.stdin:
            command=json.loads(line)
            if command["action"]=="end":
                break
            if viewer is None:
                if command["action"]!="launch":
                    raise ValueError("Not ready")
                viewer=SiteSession(sys.argv[1],command)
            viewer.action(command)
            print(json.dumps(viewer.snapshot(),separators=(",",":")),flush=True)
    finally:
        if viewer:
            viewer.close()
