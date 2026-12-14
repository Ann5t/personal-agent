"""Persistent reasoning capability negotiation and a long stateless tool loop.
Synthetic Responses server on loopback. No vendor account or user data is used.
"""
from __future__ import annotations

import argparse
import base64
import contextlib
import json
import os
import threading
import time
import tempfile
from pathlib import Path
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from uuid import uuid4

from test_device import Device, wait


class Responder(BaseHTTPRequestHandler):
    def log_message(self,*_):
        pass

    def do_POST(self):
        server = self.server
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        index = len(server.calls)
        server.calls.append(req)
        if server.mode in ("unsupported","ordinary_error","permission") and index==0:
            specific=server.mode!="ordinary_error"
            self.send_response(403 if server.mode=="permission" else 400)
            self.send_header("Content-Type","application/json")
            self.end_headers()
            err={"param":"reasoning.experimental.persistent" if specific else "model",
                 "code":"unsupported_parameter","message":"test rejection"}
            self.wfile.write(json.dumps({"error":err}).encode())
            return
        self.send_response(200)
        self.send_header("Content-Type","text/event-stream")
        self.end_headers()
        def send(event):
            self.wfile.write(("data: "+json.dumps(event)+"\n\n").encode())
            self.wfile.flush()
        if server.mode=="expired":
            send(dict(type="response.incomplete",response=dict(status="incomplete",incomplete_details={"reason":"reasoning_deadline_exceeded"})))
            return
        if server.mode=="waiting":
            server.entered.set()
            server.go.wait(10)
        output = []
        if server.mode=="native":
            if index==0:
                output.append(dict(type="reasoning_deadline",deadline="2026-12-22T12:00:00Z",reason="activated",id="deadline1"))
            output.extend([
                dict(type="current_time_reminder",id=f"now{index}",current_time="2026-12-21T12:00:00Z"),
                dict(type="clock_call",id=f"clk{index}",call_id=f"clock{index}"),
                dict(type="clock_call_output",id=f"out{index}",call_id=f"clock{index}",output="2026-12-21T12:00:01Z"),
                dict(type="reasoning",summary=[],id=f"rs{index}",encrypted_content=f"internal-only-{index}"),
                dict(type="message",role="assistant",phase="commentary",id=f"note{index}",content=[dict(type="output_text",text="测试中间进展")]),
            ])
            if index<12:
                output.append(dict(type="function_call",name="list_files",call_id=f"unique{index}",id=f"req{index}",
                                   arguments=json.dumps(dict(pattern=f"sample{index}",offset=0))))
        if not any(item["type"]=="function_call" for item in output):
            text=json.dumps(dict(action="done",answer="完成模拟检查"))
            output.append(dict(type="message",role="assistant",phase="final_answer",content=[dict(type="output_text",text=text)]))
        server.outputs.append(output)
        try:
            send(dict(type="response.completed",response=dict(status="completed",output=output,
                    usage={"input_tokens":60,"output_tokens":30})))
        except ConnectionError:
            pass


def scenario(args):
    with contextlib.ExitStack() as cleanup:
        home=Path(cleanup.enter_context(tempfile.TemporaryDirectory(prefix="pa-native-",dir=os.getenv("PA_LAB"))))
        server=cleanup.enter_context(ThreadingHTTPServer(("127.0.0.1",0),Responder))
        threading.Thread(target=server.serve_forever,daemon=True).start()
        cleanup.callback(server.shutdown)
        server.entered=threading.Event()
        server.go=threading.Event()
        cleanup.callback(server.go.set)
        host,peer=[Device(home/n,args.exe) for n in ("host","peer")]
        for obj in (host,peer):
            cleanup.callback(obj.stop)
            obj.start()
        host.manage("host",name="验证主机",ip="127.0.0.1")
        peer.pair(host,"验证手机")
        model=dict(id="test-continuation",name="测试模型",effort=["high"],persistent=True)
        svc=host.api("configure",input={"service":dict(api="responses",name="本机验证",
            endpoint=f"http://127.0.0.1:{server.server_port}",models=[model]),"key":"test"})
        choice=dict(service=svc["id"],model=model["id"],effort="high",web="off")
        def start(mode,fixed=False,budget=None):
            server.mode,server.calls,server.outputs=mode,[],[]
            project=host.api("create",kind="project",title=mode)["id"]
            host.api("upload",space=project,files=[dict(shared=True,name="sample0.txt",mime="text/plain",
                data=base64.b64encode(b"test material").decode())])
            goal=dict(calls=20,minutes=5,fixed_effort=fixed)
            if budget: goal["budget"]=budget
            answer=peer.api("send",input=dict(text="请检查这些记录",space=project,choice=choice,
                 allow_service=True,request=str(uuid4()),goal=goal))["answer"]
            return project,answer
        def summary(state):
            def ready():
                g=host.api("goal",message=answer)
                if g["progress"]["state"] in ("paused","done","stopped"):
                    return g
            outcome=wait(ready)
            p=outcome["progress"]
            assert p["state"]==state,(p,len(server.calls))
            msg=next(m for m in peer.api("thread",id=project)["messages"] if m["id"]==answer)
            for raw in (outcome,msg):
                assert "internal-only" not in json.dumps(raw)
            return p,msg

        project,answer=start("native")
        p,msg=summary("done")
        assert p["engine"]=="confirmed" and p["used"]==len(server.calls)==13,p
        assert msg["body"]=="完成模拟检查",msg["body"]
        assert msg["details"]["usage"]["reports"]==13
        for i,req in enumerate(server.calls):
            assert req["reasoning"]=={"experimental":{"persistent":{"deadline":"24h"}}}
            assert req["store"] is False and "reasoning.encrypted_content" in req["include"]
            assert [item["type"] for item in req["tools"]].count("clock")==1
            if i:
                prior=server.outputs[i-1]
                assert req["input"][-1-len(prior):-1]==prior
                assert req["input"][-1]["type"]=="function_call_output"
                assert req["input"][-1]["call_id"]==f"unique{i-1}"
                assert sum(it.get("type")=="reasoning_deadline" for it in req["input"])==1
        print("PASS 13 native requests preserved encrypted state, phases, time items and 12 local tool receipts; no replay into visible history")

        project,answer=start("unsupported")
        p,msg=summary("done")
        assert len(server.calls)==2 and p["used"]==2 and p["engine"]=="fallback"
        assert server.calls[1]["reasoning"]=={"effort":"high"}
        assert all(t["type"]!="clock" for t in server.calls[1].get("tools",[]))
        assert msg["details"]["usage"]["reports"]==1
        print("PASS explicit feature rejection alone permitted a separately counted local continuation")
        project,answer=start("unsupported",budget=dict(total=25,call=25,search=0,currency="CNY"))
        p,msg=summary("paused")
        assert len(server.calls)==1 and p["engine"]=="fallback"
        print("PASS no fallback over budget")
        project,answer=start("fixed",True)
        p,msg=summary("done")
        assert not p.get("engine") and server.calls[0]["reasoning"]==dict(effort="high")
        project,answer=start("silent")
        p,msg=summary("done")
        assert len(server.calls)==1 and p["engine"]=="unconfirmed"
        print("PASS explicit fixed effort and unconfirmed server support are distinct")
        for mode in ("expired","ordinary_error","permission"):
            project,answer=start(mode)
            p,msg=summary("paused")
            assert len(server.calls)==1
            if mode=="expired":assert "已到时" in p["label"],p
        print("PASS server time limit, unrelated 400s and permission failures did not trigger a retry")

        project,answer=start("waiting")
        assert server.entered.wait(4)
        current=peer.api("goal",message=answer)["progress"]
        assert current["engine"]=="requesting"
        peer.api("adjust_goal",message=answer,revision=current["revision"],change={"action":"stop"})
        server.go.set()
        time.sleep(.6)
        p,msg=summary("stopped")
        assert "完成模拟检查" not in msg["body"] and len(server.calls)==1
        print("PASS stopped goal rejected late model reply")


if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("exe",type=Path)
    scenario(parser.parse_args())
