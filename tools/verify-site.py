"""Browser session privacy and persistence. No real account or site is used."""
import argparse
import base64
import os
from pathlib import Path
import shutil
import contextlib
import tempfile
import time

from test_device import wait

assets = Path(__file__).resolve().parents[1] / "crates" / "runner" / "src"
controller = dict(__name__="test_controller")
for name in ("browser.py", "site.py"):
    path = assets / name
    exec(compile(path.read_bytes(), str(path), "exec"), controller)


class Example(controller["SiteSession"]):
    # Serve only this test's in-memory HTML in a disposable browser profile.
    def event(self, data):
        if data.get("method") == "Fetch.requestPaused":
            req = data["params"]
            page = req["request"]["url"].removeprefix("https://example.invalid/")
            pages = {
                "home": "<title>Home</title><p>Demo</p>",
                "pass": "<input type=password>",
                "code": '<input autocomplete="one-time-code">',
                "card": '<input autocomplete="section-billing cc-number">',
                "frame": '<iframe src="https://example.invalid/pass"></iframe>',
                "step": '<button id="save" onclick="localStorage.setItem(\'shape\',\'circle\')">Remember</button>',
                "recall": '<title>Visit</title><script>if(localStorage.getItem("shape")==="circle")document.title="Remembered"</script>',
                "shadow": '<div></div><script>let n=document.querySelector("div").attachShadow({mode:"open"});n.innerHTML="<input type=password>";n.querySelector("input").focus()</script>'
            }
            if page in pages:
                self.post("Fetch.fulfillRequest",requestId=req["requestId"],responseCode=200,
                          responseHeaders=[dict(name="Content-Type",value="text/html; charset=utf-8")],
                          body=base64.b64encode(pages[page].encode()).decode())
            else:
                self.post("Fetch.failRequest",requestId=req["requestId"],errorReason="BlockedByClient")
            return
        return super().event(data)

    def visit(self, page):
        self.loaded=False
        self.action(dict(action="open",url="https://example.invalid/"+page))
        def ready():
            frame = self.snapshot()
            return frame if self.loaded and frame["site"]=="example.invalid" else None
        return wait(ready,timeout=8)


def find_browser():
    if os.name=="nt":
        for key in ["ProgramFiles(x86)","ProgramFiles"]:
            p = Path(os.getenv(key,"")) / "Microsoft/Edge/Application/msedge.exe"
            if p.is_file():
                return str(p)
    return shutil.which("chromium") or shutil.which("chromium-browser") or shutil.which("google-chrome")


def main():
    args = argparse.ArgumentParser()
    args.add_argument("--browser", default=find_browser())
    opts = args.parse_args()
    if not opts.browser:
        args.error("No local browser is installed")
    with tempfile.TemporaryDirectory(prefix="pa-site-test-",dir=os.getenv("PA_LAB")) as home, contextlib.chdir(home):
        keep=("SystemRoot","windir","ProgramData","ProgramFiles","ProgramFiles(x86)","SystemDrive","PATH","LANG")
        env={k:os.environ[k] for k in keep if k in os.environ}
        os.environ.clear()
        os.environ.update(env, TEMP=home,TMP=home,HOME=home,USERPROFILE=home)
        for key, sub in [("APPDATA","Roaming"),("LOCALAPPDATA","Local")]:
            d=Path(home)/"AppData"/sub
            d.mkdir(parents=True)
            os.environ[key]=str(d)
        profile = str(Path(home) / "test-only")
        for position in range(3):
            directory = profile if position<2 else str(Path(home)/"different")
            Path(directory).mkdir(exist_ok=True)
            app = Example(opts.browser, {"profile":directory,"port":1,"pass":"test"})
            try:
                if position==0:
                    assert not app.visit("home")["private"]
                    for sample in ("pass","code","card","frame","shadow"):
                        assert app.visit(sample)["private"],sample
                    print("PASS password, one-time code, payment fields, iframe and focused shadow input blocked")
                    assert not app.visit("step")["private"]
                    app.action(dict(action="click",x=23,y=15))
                else:
                    assert not app.visit("recall")["private"]
                    title = app.call("Runtime.evaluate",expression="document.title")["result"]["value"]
                    assert title==("Remembered" if position==1 else "Visit")
            finally:
                app.close()
                time.sleep(.7)
        print("PASS same dedicated profile kept the test setting; a separate profile did not have it")


if __name__=="__main__":
    main()
