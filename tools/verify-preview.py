"""Exercise a real isolated browser through two paired peers and the service.
Supply the installed Windows application, or run under Linux as an ordinary user.
"""
from __future__ import annotations

import argparse
from base64 import b64encode, b64decode
from contextlib import ExitStack
from pathlib import Path
import socket
import tempfile
import time
import uuid

from test_device import Device, wait


def rejects(action):
    try:
        action()
    except RuntimeError as error:
        assert "422" in str(error) or "409" in str(error), str(error)
        return
    raise AssertionError("operation should have been rejected")


def exercise(base, exe, port):
    host, phone, worker = [Device(base / name, exe) for name in ("host", "phone", "worker")]
    with ExitStack() as stack:
        for peer in (host, phone, worker):
            stack.callback(peer.stop)
            peer.start()
        host.manage("host", name="主设备", ip="127.0.0.1")
        phone.pair(host, "手机")
        worker.pair(host, "预览电脑")
        space = phone.api("create", kind="project", title="产品页面")["id"]
        # Exercise ordinary network requests and navigation to a test-only
        # listener. No service should see a request from this document.
        url = f"http://127.0.0.1:{port}/image"
        text = f"""<!doctype html><meta charset=utf-8>
        <style>body{{margin:0;height:1800px}}button{{width:100%;height:165px;
        background:#009177;color:white}}p{{width:530px}}</style>
        <button onclick="this.style.background='blue';this.textContent='DONE';
          fetch('{url}').catch(()=>{{}})">Start</button>
        <p>Test</p><img src="{url}"><iframe src="{url}"></iframe>
        <script>fetch('{url}').catch(()=>{{}})</script>
        <form action="{url}" method=post></form>
        <script>document.forms[0].submit()</script>"""

        def upload(html):
            return dict(name="页面.html", mime="text/html", shared=True,
                        data=b64encode(html.encode()).decode())

        doc = host.api("upload", space=space, files=[upload(text)])[0]
        source = dict(type="document", id=doc["id"], version=1)

        def preview(method, peer=phone, **params):
            return peer.api("preview", input=dict(kind=method, **params))

        def review():
            return preview("options", source=source)

        assert not review()["targets"]
        assert not worker.manage("status")["preview"]["enabled"]
        assert worker.manage("preview", enabled=True, workspace=worker.workspace)["preview"]["ready"]
        wait(lambda: review()["targets"])
        info = review()
        assert [t["name"] for t in info["targets"]] == ["预览电脑"]
        assert not host.api("targets"), "HTML permission must not enable Python"
        target = info["targets"][0]["code"]

        def begin(info, peer=phone):
            return preview("begin", peer, source=source, ticket=info["ticket"], target=target)["active"]

        rejects(lambda: begin(info, host))
        info = review()
        host.api("revise", id=doc["id"], base=1, file=upload(text + "\n"))
        rejects(lambda: begin(info))
        source["version"] = 2
        info = review()
        sid = begin(info)
        assert sid == review()["active"]
        mine, other = str(uuid.uuid4()), str(uuid.uuid4())

        def view(peer=phone, viewer=mine):
            return preview("view", peer, id=sid, viewer=viewer)

        def ready():
            data = view()
            return data if data.get("frame") and not data["busy"] else None

        def change(state, kind="input", peer=phone, viewer=mine, **params):
            return preview("control", peer, id=sid, viewer=viewer, revision=state["revision"],
                           change=dict(kind=kind, **params))

        initial = wait(ready)
        assert initial["frame"]["width"] == 360 and initial["frame"]["overflow"]
        assert b64decode(initial["frame"]["image"], validate=True).startswith(b"\xff\xd8")
        tap = dict(action="tap", x=145, y=86)
        rejects(lambda: change(initial, operation=tap))
        held = change(initial, "take")
        assert held["mine"] and held["held"]
        spectator = view(host, other)
        assert spectator["held"] and not spectator["mine"]
        rejects(lambda: change(spectator, "take", host, other))
        rejects(lambda: change(held, peer=host, operation=tap))
        rejects(lambda: change(held, operation=dict(action="tap", x=360, y=0)))
        rejects(lambda: change(held, operation=dict(action="start", html="new")))
        assert change(held, operation=tap)["busy"]
        rejects(lambda: change(held, operation=tap))
        after = wait(ready)
        assert after["frame"]["image"] != initial["frame"]["image"]
        assert after["frame"] == view(host, other)["frame"]
        change(after, operation=dict(action="size", wide=True))
        wide = wait(ready)
        assert wide["frame"]["width"] == 1100 and not wide["frame"]["overflow"]
        change(wide, operation=dict(action="scroll", x=100, y=45, dy=420))
        moved = wait(ready)
        assert moved["frame"]["image"] != wide["frame"]["image"]
        assert change(moved, "give")["busy"]
        assert not wait(ready)["held"]
        print("PASS: version/consent, real paired browser, read-only view, exclusive input, resize, scroll", flush=True)

        preview("end", id=sid)
        rejects(view)
        rejects(lambda: begin(info))
        saved = source
        import io
        import zipfile
        snapshot=io.BytesIO()
        with zipfile.ZipFile(snapshot,mode="w",compression=zipfile.ZIP_DEFLATED) as archive:
            archive.writestr("tools/private.js","throw new Error()")
            archive.writestr("app/.secret/private.js","throw new Error()")
            archive.writestr("app/plugin.py","private")
            archive.writestr("app/tokens.json","private")
            archive.writestr("app/other.htm","another page")
            archive.writestr("app/样式 表.css",
                   "body{margin:0}button{width:100%;height:165px;color:red}body.wide{width:510px}")
            archive.writestr("app/badge.svg",'<svg xmlns="http://www.w3.org/2000/svg" width="50" height="40"/>')
            archive.writestr("app/index.html",f"""<!doctype html><meta charset=utf-8>
            <link rel="stylesheet" href="./样式 表.css?v=2">
            <button>OK</button><img src="badge.svg">
            <script type="module" src="./js/menu.mjs"></script>
            <script>fetch('{url}').catch(()=>{{}})</script>""")
            archive.writestr("app/js/menu.mjs",'''import {change} from "./lib.js"
document.body.classList.add("wide")
document.querySelector('button').onclick=change
''')
            archive.writestr("app/js/lib.js",'export function change(){document.body.classList.remove("wide")}')
            archive.writestr("app/bad/page.html",'<link rel="stylesheet" href="missing.css"><script>throw new Error()</script>')
        uploaded=dict(name="网页目录.zip",mime="application/zip",shared=True,
                      data=b64encode(snapshot.getvalue()).decode())
        archive=host.api("upload",space=space,files=[uploaded])[0]
        source=dict(type="bundle",id=archive["id"],version=1,entry="app/index.html")
        review1=review()
        assert sorted(review1["assets"])==["badge.svg","js/lib.js","js/menu.mjs","样式 表.css"],review1
        source["entry"]="app/bad/page.html"
        rejects(lambda:begin(review1))
        sid=begin(review())
        faulty=wait(ready)
        assert faulty["frame"]["issues"]>0
        preview("end",id=sid)
        source["entry"]="app/index.html"
        old=review()
        with zipfile.ZipFile(snapshot,mode="a") as changed:
            changed.writestr("app/new.css","strong{color:blue}")
        uploaded["data"]=b64encode(snapshot.getvalue()).decode()
        host.api("revise",id=archive["id"],base=1,file=uploaded)
        rejects(lambda:begin(old))
        source["version"]=2
        sid=begin(review())
        rendered=wait(ready)
        def observed(status):
            return {k:v for k,v in status["frame"].items() if k!="image"}
        assert rendered["frame"]["overflow"] and not rendered["frame"]["issues"],observed(rendered)
        change(change(rendered,"take"),operation=tap)
        clicked=wait(ready)
        assert not clicked["frame"]["overflow"] and not clicked["frame"]["issues"],observed(clicked)
        preview("end",id=sid)
        print("PASS: selected web assets, UTF-8 paths, modules, CSS and SVG in a real browser, approval bound to entry and version, offline errors reported",flush=True)
        source=saved
        info = review()
        sid = begin(info)
        fresh = wait(ready)
        assert fresh["frame"]["width"] == 360
        assert fresh["frame"]["image"] == initial["frame"]["image"]
        change(fresh, "take")
        preview("leave", id=sid, viewer=mine)
        change(wait(ready), "take", host, other)
        assert not view()["mine"]
        peers = host.manage("status")["host"]["peers"]
        worker_id = next(p["device"]["id"] for p in peers if p["device"]["name"] == "预览电脑")
        host.manage("remove", id=worker_id)
        rejects(view)
        assert not review()["targets"]
        worker.manage("switch", remote=False)
        assert not worker.manage("status")["preview"]["enabled"]
        time.sleep(1.5)
        print("PASS: one-time launch, new profile, handover, revocation, no workspace carry-over", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("executable", type=Path)
    with socket.socket() as listener, tempfile.TemporaryDirectory() as directory:
        listener.bind(("127.0.0.1", 0))
        listener.listen()
        listener.settimeout(.3)
        exercise(Path(directory), parser.parse_args().executable, listener.getsockname()[1])
        try:
            conn, _ = listener.accept()
        except TimeoutError:
            print("PASS: no loopback listener connection from page image, frame, form or fetch")
        else:
            conn.close()
            raise AssertionError("page unexpectedly reached listener")
