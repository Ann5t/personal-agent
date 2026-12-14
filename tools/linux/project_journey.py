"""One personal project across isolated client networks, with real tool launches.

Invoked from verify-network.py --project. Synthetic measurements, a real local
Chromium preview, no Internet, real process and link failures, no vendor keys.
"""
from __future__ import annotations

import base64
import contextlib
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import sqlite3
import threading
import uuid

from test_device import wait


class Model(BaseHTTPRequestHandler):
    """Respond using the aliases actually offered this turn, never device UUIDs."""
    def log_message(self, *_):
        pass

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.calls.append(data)
        if len(self.server.calls) == 1:
            params = next(t["function"]["parameters"] for t in data["tools"]
                          if t["function"]["name"] == "propose_device_tool")
            text = params["properties"]["action"]["description"]
            devices = json.loads(text[text.index("["):])
            by_title = {item["name"]: item["action"] for item in devices}
            calls = [dict(id=f"review-{index}", type="function",
                          function=dict(name="propose_device_tool",
                                        arguments=json.dumps({"action": by_title[title]})))
                     for index,title in enumerate(["检查页面", "采集读数"])]
            message = dict(content="", tool_calls=calls)
            reason = "tool_calls"
        else:
            message = dict(content="已记下补充要求，保留原始读数。")
            reason = "stop"
        body = json.dumps({"choices":[{"message":message,"finish_reason":reason}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type","application/json")
        self.send_header("Content-Length",str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def upload(name, data):
    return {"name":name,"data":base64.b64encode(data).decode(),"mime":"","shared":True}


def register(device, title, content):
    program = device.home / "qa-source.py"
    program.write_text(content, encoding="utf-8")
    device.manage("register_program",workspace=device.workspace,
                  spec={"title":title,"input":True,"impact":"校验测试样本，在本次验收的临时目录写入回执",
                        "path":str(program), "seconds":90})


def preview(phone, peer, doc):
    def call(station, kind, **params):
        return station.api("preview",input=dict(kind=kind,**params))
    source = dict(type="document",id=doc["id"],version=doc["version"])
    def ready():
        entry = call(phone,"options",source=source)
        return entry if entry["targets"] else None
    options = wait(ready,35)
    target, = options["targets"]
    assert target["name"] == "工作电脑"
    launch = call(phone, "begin", ticket=options["ticket"],target=target["code"],source=source)
    sid = launch["active"]
    owner, visitor = str(uuid.uuid4()),str(uuid.uuid4())

    def frame():
        value = call(phone,"view",id=sid,viewer=owner)
        return value if value.get("frame") and not value["busy"] else None

    def control(state, kind, **fields):
        return call(phone,"control",id=sid,viewer=owner,revision=state["revision"],
                    change=dict(kind=kind,**fields))

    original = wait(frame,30)
    assert base64.b64decode(original["frame"]["image"]).startswith(b"\xff\xd8")
    held = control(original,"take")
    observed = call(peer,"view",id=sid,viewer=visitor)
    assert held["mine"] and not observed["mine"] and observed["held"]
    control(held,"input",operation=dict(action="tap",x=70,y=45))
    updated = wait(frame)
    assert original["frame"]["image"] != updated["frame"]["image"]
    assert updated["frame"] == call(peer,"view",id=sid,viewer=visitor)["frame"]
    control(updated,"give")
    assert not wait(frame)["held"]
    call(phone,"end",id=sid)
    print("PASS: actual Chromium preview, phone controls one change, peer sees it, lease handed back.",flush=True)


def exercise(stack, host, phone, worker, desktop, later, switch, ip, endpoint):
    with switch(host.namespace):
        model=ThreadingHTTPServer(("127.0.0.1",0),Model)
        model.calls=[]
        threading.Thread(target=model.serve_forever,daemon=True).start()
        stack.callback(model.server_close)
        stack.callback(model.shutdown)

    def join(device, name):
        invitation=host.manage("issue_code")
        device.manage("join",code=invitation["code"],name=name,confirmed=endpoint)
        device.workspace=device.manage("poll")["active"]["id"]
        assert device.workspace==phone.workspace

    join(desktop,"工作电脑")
    desktop.manage("executor",workspace=desktop.workspace,enabled=True)
    state=desktop.manage("preview",enabled=True,workspace=desktop.workspace)
    assert state["preview"]["ready"], state["preview"]
    waits = """
import pathlib,time
root=pathlib.Path({root!r})
sample=pathlib.Path("input.bin").read_bytes()
with (root/"started").open("a") as log:
    log.write("one\\n")
def gate():
    for _ in range(700):
        if (root/"finish").exists():
            return
        time.sleep(.1)
    raise RuntimeError("test did not release process")
"""
    page=b"""<!doctype html><meta charset=utf-8>
    <button style="width:245px;height:140px;background:blue"
     onclick="this.style.background='green';this.textContent='APPLIED'">Use new setting</button>"""
    table=b"sample,ms\n0,167\n1,163\n2,162"
    register(desktop, "检查页面", waits.format(root=str(desktop.home))+
             "assert b'Use new setting' in sample\nprint('checking',flush=True)\n"
             "gate()\nprint('reviewed one button')\n")
    register(worker,"采集读数", waits.format(root=str(worker.home))+
             f"assert sample=={table!r}\n"
             "print('sample,ms\\n0,165',flush=True)\ngate()\nprint('1,167\\n2,164')\n")
    wait(lambda:sum(len(d.get("tools",[])) for d in phone.api("targets"))==2)
    choice_id=desktop.api("configure",input={"service":{
        "name":"项目测试","api":"chat","models":[{"id":"review"}],
        "endpoint":f"http://127.0.0.1:{model.server_port}"},"key":""})["id"]
    opts=dict(desktop.api("overview")["defaults"],model="review",service=choice_id)
    project=desktop.api("create",kind="project",title="读数对照")["id"]
    html, first=desktop.api("upload",space=project,files=[
        upload("页面.html",page),upload("采样.csv",b"sample,ms\n0,131\n1,140")])
    current=desktop.api("revise",id=first["id"],base=1,file=upload("采样.csv",table))

    def say(device,text):
        return device.api("send",input=dict(space=project,text=text,request=str(uuid.uuid4()),
                                             choice=opts,allow_service=True))
    sent=say(desktop,"工作电脑检查页面，执行电脑采集三次读数。")

    def thread(station=phone):
        return station.api("thread",id=project)

    def get_runs():
        page=thread()
        assert not any(m["phase"]=="failed" for m in page["messages"]), page["messages"][-1]["details"].get("error")
        return {r["ticket"]["proposal"]["title"]:r for r in page["runs"]}

    wait(lambda:len(get_runs())==2)
    tasks=get_runs()
    assert all(t["stage"]=="waiting" and t["ticket"]["message"]==sent["answer"] for t in tasks.values())
    assert not any((machine.home/"started").exists() for machine in (desktop,worker))

    def approve(client,run,doc):
        grant={k:doc[k] for k in ("id","name","size","version","digest")}
        return client.api("decide",id=run["ticket"]["id"],fingerprint=run["fingerprint"],decision="allow",input=grant)
    approve(phone,tasks["检查页面"],html)
    wait(lambda:"checking" in get_runs()["检查页面"]["output"])
    assert get_runs()["采集读数"]["stage"]=="waiting"
    follow=say(phone,"另外，保留原始读数。")
    wait(lambda:any(m["id"]==follow["answer"] and m["phase"]=="complete" for m in thread()["messages"]))
    assert get_runs()["检查页面"]["stage"]=="running"
    assert not (worker.home/"started").exists()
    print("PASS: one message proposed two tasks. Phone added a request, one live and one waiting.",flush=True)
    preview(phone,desktop,html)
    assert get_runs()["检查页面"]["stage"]=="running"
    assert not (worker.home/"started").exists()
    measurement=tasks["采集读数"]
    with ThreadPoolExecutor(2) as pool:
        results=list(pool.map(lambda d:approve(d,measurement,current),(desktop,phone)))
    assert results[0]["fingerprint"]==results[1]["fingerprint"]
    wait(lambda:"0,165" in get_runs()["采集读数"]["output"])
    runid=measurement["ticket"]["id"]
    ip("link","set",f"line{worker.name}","down")
    try:
        (worker.home/"finish").touch()
        (desktop.home/"finish").touch()
        restored=phone.api("restore",id=first["id"],base=2,version=1)
        assert restored["version"]==3 and restored["digest"]==first["digest"]
        def pending():
            with contextlib.closing(sqlite3.connect(worker.home/"assistant.sqlite3")) as db:
                return db.execute("SELECT state FROM receipts WHERE id=?",(runid,)).fetchone()==("pending",)
        wait(pending)
        wait(lambda:get_runs()["检查页面"]["stage"]=="completed")
        assert "reviewed one button" in get_runs()["检查页面"]["output"]
        assert "2,164" not in get_runs()["采集读数"]["output"]
        print("PASS: two clients approved once. Only worker lost the link after 165 ms; desktop completed and old version restored.",flush=True)
    finally:
        ip("link","set",f"line{worker.name}","up")
    wait(lambda:get_runs()["采集读数"]["stage"]=="completed",55)
    measurement=get_runs()["采集读数"]
    assert measurement["output"].splitlines()==["sample,ms","0,165","1,167","2,164"]
    for machine in (desktop,worker):
        assert (machine.home/"started").read_text().splitlines()==["one"]
    outcome=phone.api("preview_result",id=runid)
    assert outcome["target"]["version"]==3 and outcome["saved"] is None
    assert outcome["table"]["rows"]==[["0","165"],["1","167"],["2","164"]]
    join(later,"出差电脑")
    assert len(thread(later)["runs"])==2
    assert all(m["phase"]=="complete" for m in thread(later)["messages"])
    action=dict(id=runid,fingerprint=measurement["fingerprint"])
    try:
        later.api("keep_result",**action,base=2)
        raise AssertionError("stale approval")
    except RuntimeError as error:
        assert "重新核对" in str(error)
    assert later.api("content",id=first["id"])["document"]["digest"]==first["digest"]
    with ThreadPoolExecutor(2) as pool:
        all_saved=list(pool.map(lambda d:d.api("keep_result",**action,base=3), (later,phone)))
    assert all(doc["id"]==first["id"] and doc["version"]==4 for doc in all_saved)
    downloaded=later.api("content",id=first["id"],download=True)
    assert downloaded["origin"]==[sent["answer"],runid]
    assert base64.b64decode(downloaded["data"])==b"sample,ms\n0,165\n1,167\n2,164"
    assert desktop.api("content",id=first["id"],version=2)["document"]["digest"]==current["digest"]
    assert len(model.calls)==2
    assert len(get_runs())==2
    assert len(phone.api("versions",id=first["id"]))==4
    print("PASS: no duplicate, complete receipt, late approval rejected, reviewed v4 adopted once, fresh device verified bytes and provenance.",flush=True)
