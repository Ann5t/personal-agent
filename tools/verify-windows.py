"""Isolated browser / guest and remote leases. Uses ONLY disposable test profiles.
Use --example for a public IANA page. Otherwise the test needs no internet.
"""
from __future__ import annotations

import argparse
import base64
from concurrent.futures import ThreadPoolExecutor
import contextlib
import json
import os
from pathlib import Path
import runpy
import threading
from http.server import ThreadingHTTPServer
import tempfile
import time
import uuid

from test_device import Device, wait


def call(d, kind, **body):
    return d.api("window",input=dict(kind=kind,**body))


def blocked(callback):
    try:
        callback()
    except RuntimeError:
        return True
    raise AssertionError("unexpected input acceptance")


def assistant(host, tablet, sid, viewer, perform, view, fresh):
    provider = runpy.run_path(str(Path(__file__).with_name("verify-assistant.py")))["Provider"]
    with ThreadingHTTPServer(("127.0.0.1", 0), provider) as server:
        server.calls = []
        server.gate = threading.Event()
        op = ("suggest_input", dict(action="click", x=94, y=122, dy=0, text="", reason="单击测试位置"))
        server.actions = [op, op, ("suggest_input", dict(op[1], action="power")), op]
        threading.Thread(target=server.serve_forever, daemon=True).start()
        endpoint = f"http://127.0.0.1:{server.server_port}"
        model = dict(id="visual", name="测试视觉", images=True)
        svc = host.api("configure", input={"service": dict(name="看图", endpoint=endpoint,
                        api="chat", models=[model]), "key":"test-provider"})
        choice = dict(service=svc["id"], model=model["id"], web="off")

        def submit(shot, **override):
            req = dict(session=sid, viewer=viewer, choice=choice, revision=shot["revision"],
                       number=shot["number"], endpoint=svc["endpoint"], task="请给个位置建议")
            req.update(override)
            return call(tablet, "suggest", request=req)

        def done():
            def pending():
                value = view()
                if value["fresh"] and (not value["plan"] or not value["plan"]["working"]):
                    return value
            return wait(pending)

        shot = fresh()
        blocked(lambda:submit(shot, number=shot["number"] + 1))
        blocked(lambda:submit(shot, endpoint="https://invalid.test/"))
        blocked(lambda:submit(shot, choice=dict(choice,web="multiple")))
        assert not server.calls
        submit(shot)
        blocked(lambda:submit(shot))
        result = done()
        assert result["count"] == shot["count"] and len(server.calls)==1
        plan = result["plan"]
        assert plan["action"]["x"] == 94 and plan["action"]["y"] == 122
        raw = json.dumps(server.calls[0], ensure_ascii=False)
        assert raw.count(shot["frame"]["image"]) == 1 and "请给个位置建议" in raw
        assert "suggest_input" in raw and not any(k in raw for k in ["list_files","test-provider","run_python","web_search"])
        blocked(lambda:perform(result["revision"], "allow", nonce="old"))
        perform(result["revision"],"decline",nonce=plan["nonce"])
        blocked(lambda:perform(result["revision"],"allow",nonce=plan["nonce"]))
        print("PASS only one approved frame was supplied to a visual provider, rejected unapproved action",flush=True)

        submit(fresh())
        wait(lambda:len(server.calls)==2)
        assert view()["plan"]["working"]
        perform(view()["revision"],"take")
        private = fresh()
        server.gate.set()
        blocked(lambda:submit(private))
        assert len(server.calls)==2 and not fresh()["plan"]
        perform(private["revision"],"give")
        submit(fresh())
        rejected = done()
        assert not rejected["plan"] and rejected["count"]==shot["count"] and rejected["note"]
        submit(fresh())
        proposed = done()
        nonce = proposed["plan"]["nonce"]
        perform(proposed["revision"], "allow", nonce=nonce)
        blocked(lambda:perform(proposed["revision"], "allow", nonce=nonce))
        approved = fresh()
        assert approved["count"] == shot["count"]+1, approved["note"]
        submit(approved)
        text = done()
        assert text["plan"]["reason"] == "核对完毕" and text["plan"]["action"] is None
        blocked(lambda:perform(text["revision"],"allow",nonce=text["plan"]["nonce"]))
        perform(text["revision"],"decline",nonce=text["plan"]["nonce"])
        assert fresh()["count"] == approved["count"]
        print("PASS takeover cancelled an in-flight suggestion, rejected power, exactly one approved click, no input for text answer", flush=True)
        server.shutdown()


def exercise(base, args):
    with contextlib.ExitStack() as stack:
        host, tablet, worker = (Device(base/key, args.exe) for key in ("host","tablet","worker"))
        for d in [host,tablet,worker]:
            stack.callback(d.stop)
            d.start()
        host.manage("host",name="本地测试",ip="127.0.0.1")
        tablet.pair(host,"测试平板")
        worker.pair(host,"验证机")
        env = "desktop" if args.disk else "browser"
        params = dict(window=env, workspace=worker.workspace)
        assert not call(host,"list")
        blocked(lambda:tablet.api("set_window",**params,enabled=True))
        if args.disk:
            before = args.disk.read_bytes()
            args.disk=args.disk.resolve()
        state = worker.manage("set_window", **params, enabled=True, image=str(args.disk) if args.disk else None,
                              **({"dns": "cloudflare"} if args.example else {}))
        assert state["windows"][env]["ready"]
        item, = wait(lambda:call(tablet,"list"))
        assert item["name"]=="验证机" and not item["session"]
        viewer, observer = uuid.uuid4().hex, uuid.uuid4().hex
        sid = call(tablet,"start",offer=item["offer"],viewer=viewer)["session"]
        blocked(lambda:call(host,"start",offer=item["offer"],viewer=observer))

        def view(owner=True):
            return call(tablet if owner else host,"view",session=sid,viewer=viewer if owner else observer)
        def perform(rev,kind,owner=True,**body):
            return call(tablet if owner else host,"control",session=sid,viewer=viewer if owner else observer,
                        revision=rev,change=dict(kind=kind,**body))
        def fresh(owner=True):
            def grab():
                result=view(owner)
                if not result["busy"] and result["fresh"] and result.get("frame"):
                    return result
            return wait(grab,timeout=30)
        def tap(**params):
            shot=fresh()
            perform(shot["revision"],"input",operation=params)
            return fresh()

        current = fresh()
        assert current["mine"] and not current["hidden"]
        assert current["frame"]["image"].startswith("/9j/")
        assert view(False)["hidden"] and view(False)["frame"] is None
        blocked(lambda:perform(current["revision"],"take",False))
        blocked(lambda:perform(current["revision"],"input",False,operation=dict(action="click",x=23,y=42)))
        blocked(lambda:perform(current["revision"],"input",operation=dict(action="click",x=2048,y=40)))
        blocked(lambda:perform(current["revision"],"input",operation=dict(action="open",url="file:///private")))
        assert view()["count"]==0
        print("PASS enabled locally, only private controller sees the screen, rejected unsuitable inputs",flush=True)
        if args.disk:
            time.sleep(1.5)
            shot=fresh()
            value=tap(action="type",text="A7/0: Hello.")
            assert value["frame"]["image"]!=shot["frame"]["image"]
            tap(action="key",key="Enter")
            tap(action="click",x=101,y=112,double=True)
            assert args.disk.read_bytes()==before
        else:
            value=tap(action="size",wide=False)
            assert value["frame"]["width"]==360
            blocked(lambda:tap(action="open",url="https://localhost/"))
            blocked(lambda:tap(action="open",url="https://127.0.0.1/"))
            if args.example:
                value=tap(action="open",url="https://example.org/")
                time.sleep(1.3)
                value=fresh()
                if args.shot: args.shot.write_bytes(base64.b64decode(value["frame"]["image"]))
                assert value["frame"]["site"]=="example.org", {k:v for k,v in value["frame"].items() if k!="image"}
            tap(action="scroll",x=100,y=220,dy=210)
        if args.shot:
            args.shot.write_bytes(base64.b64decode(fresh()["frame"]["image"]))
        print("PASS real isolated screen and actual input",flush=True)
        state=fresh()
        perform(state["revision"],"give")
        blocked(lambda:perform(state["revision"],"input",operation=dict(action="key",key="Enter")))
        watch=fresh(False)
        assert not watch["mine"] and not watch["held"]
        assert watch["frame"]["image"] and fresh()["count"]==state["count"]
        def try_take(owner):
            try:
                perform(watch["revision"],"take",owner)
                return True
            except RuntimeError:
                return False
        with ThreadPoolExecutor(2) as pool:
            results=list(pool.map(try_take,[True,False]))
        assert sum(results)==1,results
        one=results[0]
        fresh(one)
        assert not view(not one)["frame"]
        perform(fresh(one)["revision"],"give",one)
        current=fresh()
        assert not current["held"]
        blocked(lambda:perform(watch["revision"],"take"))
        print("PASS handoff, cross-client simultaneous requests and expired control sequence", flush=True)
        if args.model:
            assistant(host,tablet,sid,viewer,perform,view,fresh)
        if args.disconnect:
            perform(fresh()["revision"],"take")
            lease=fresh()
            time.sleep(14)
            lost=view()
            assert not lost["mine"] and lost["hidden"]
            blocked(lambda:perform(lease["revision"],"input",operation=dict(action="key",key="Enter")))
            perform(lost["revision"],"take")
            assert fresh()["count"]==lease["count"]
            print("PASS expired private lease locked input and hid frames until takeover", flush=True)
        perform(fresh()["revision"],"end")
        blocked(lambda:view())
        state=worker.manage("set_window",**params,enabled=False)
        assert not state["windows"][env]["enabled"] and state["windows"][env]["saved"]
        wait(lambda:not call(host,"list"))
        time.sleep(2.5)
        worker.manage("set_window",**params,enabled=True)
        again, = wait(lambda:call(host,"list"))
        sid=call(tablet,"start",offer=again["offer"],viewer=viewer)["session"]
        assert fresh()["mine"]
        # Leave the controller and environment running. An immediate explicit
        # erase after disabling must wait for the executing process to exit.
        worker.manage("set_window",**params,enabled=False)
        result=worker.manage("set_window",**params,enabled=False,erase=True)
        assert not result["windows"][env]["saved"]
        wait(lambda:not call(host,"list"))
        blocked(lambda:view())
        if args.disk:
            assert args.disk.read_bytes()==before
        print("PASS disable, reopen retained profile, explicitly remove only the dedicated copy",flush=True)


if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("exe",type=Path)
    parser.add_argument("--disk",type=Path)
    parser.add_argument("--example",action="store_true")
    parser.add_argument("--disconnect",action="store_true")
    parser.add_argument("--model",action="store_true")
    parser.add_argument("--shot",type=Path)
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="pa-live-",dir=os.getenv("PA_LAB")) as home:
        try:
            exercise(Path(home),args)
        finally:
            # A stopped Windows job closes the browser handles asynchronously.
            if os.name=="nt":time.sleep(1.5)
