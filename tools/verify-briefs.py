"""Explicit scheduled briefs, real local scheduler + two processes, no account or public endpoint."""
import contextlib
import json
import threading
import time
import uuid
from datetime import datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import runpy

from test_device import Device, wait

helpers=runpy.run_path(str(Path(__file__).with_name("verify-assistant.py")))


class Provider(BaseHTTPRequestHandler):
    def log_message(self,*_):
        pass

    def do_POST(self):
        body=json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        state=self.server
        stamp=datetime.now(timezone(timedelta(hours=8))).date().isoformat()
        if self.path=="/brave/web/search":
            state.queries.append(body)
            if state.delay:
                state.gate.wait(timeout=30)
            data={"web":{"results":[
                dict(title="日报",url="https://example.org/fresh",description="today-27",page_age=stamp),
                dict(title="一年前的报道",url="https://example.org/old",description="old-99",page_age="2001-01-01"),
            ]}}
        else:
            assert self.path=="/chat/completions"
            state.calls.append(body)
            if state.hold:
                state.gate.wait(timeout=30)
            data=dict(choices=[dict(message={"content":"已核对本日摘要。"},finish_reason="stop")],
                      usage=dict(prompt_tokens=84,completion_tokens=22))
        try:
            self.send_response(200)
            self.send_header("Content-Type","application/json")
            self.end_headers()
            self.wfile.write(json.dumps(data).encode())
        except ConnectionError:
            pass


def exercise(root,exe,_):
    with contextlib.ExitStack() as stack:
        host,phone=(Device(root/n,exe) for n in ("host","phone"))
        for d in host,phone:
            stack.callback(d.stop)
            d.start()
        host.manage("host",name="主设备",ip="127.0.0.1")
        phone.pair(host,"随身平板")
        service=ThreadingHTTPServer(("127.0.0.1",0),Provider)
        service.queries,service.calls=[],[]
        service.delay=service.hold=False
        service.gate=threading.Event()
        stack.callback(service.server_close)
        stack.callback(service.shutdown)
        stack.callback(service.gate.set)
        threading.Thread(target=service.serve_forever,daemon=True).start()
        addr=f"http://127.0.0.1:{service.server_port}"
        model=host.api("configure",input=dict(service=dict(name="写手",endpoint=addr,api="chat",models=[dict(id="qa")]),key="dummy"))
        src=host.api("configure",input=dict(service=dict(name="公开信息",endpoint=addr+"/brave",api="brave",models=[]),key="dummy2"))
        chosen=dict(service=model,model="qa",native=False,sources=[src],terms="今日 AI 资讯")
        space=host.api("create",kind="project",title="本机秘密不公开")["id"]
        host.api("upload",space=space,files=[helpers["upload"]("内部.txt",b"no-disclosure")])
        def proposal(brief,repeat="daily",delay=1800):
            return dict(action="add",request=str(uuid.uuid4()),space=space,timing=dict(
                brief=brief,title="整理今日 AI 资讯，需要中文摘要",due=int(time.time()*1000)+delay,repeat=repeat,offset_minutes=480))
        def notices():
            return host.api("inbox")["notices"]
        def get(item):
            return next(x for x in host.api("reminders") if x["id"]==item["id"])
        for spec in [dict(chosen,terms="token=oops"),dict(chosen,sources=[src,src]),
                     dict(chosen,native=True),dict(chosen,service=dict(model,endpoint=addr+"/different"))]:
            try:
                phone.api("reminder",change=proposal(spec))
                raise AssertionError("unexpected access")
            except RuntimeError as err:
                assert "422" in str(err)
        assert not service.calls and not service.queries
        first=proposal(chosen)
        item=phone.api("reminder",change=first)
        assert host.api("reminder",change=first)==item
        phone.stop()
        host.stop()
        time.sleep(2.2)
        host.start()
        wait(lambda:notices(),timeout=24)
        assert len(service.queries)==len(service.calls)==1
        query=service.queries[0]["q"]
        assert "需要中文摘要" not in query and datetime.now(timezone(timedelta(hours=8))).date().isoformat() in query
        req=json.dumps(service.calls[0],ensure_ascii=False)
        assert "today-27" in req and "old-99" not in req and "本机秘密" not in req and "内部.txt" not in req
        assert not service.calls[0].get("tools")
        note,=notices()
        assert note["summary"]=="已核对本日摘要。" and note["brief"]["usage"]["reports"]==1,note
        assert [x["url"] for x in note["brief"]["links"]]==["https://example.org/fresh"]
        assert get(item)["timing"]["due"]==first["timing"]["due"]+86400000
        phone.start()
        wait(lambda:phone.api("inbox_signal").get("latest")==note["id"])
        print("PASS missed one brief with date, vetted links and usage, no project or file leakage, same receipt on reconnection",flush=True)
        service.delay=True
        slow=phone.api("reminder",change=proposal(chosen,"once"))
        wait(lambda:len(service.queries)==2,timeout=22)
        active=get(slow)
        assert active["running"]
        phone.api("reminder",change=dict(action="pause",id=slow["id"],revision=active["revision"]))
        service.gate.set()
        time.sleep(.9)
        assert len(service.calls)==len(notices())==1 and get(slow)["paused"]
        print("PASS pause while a search is in flight prevents the next model request and publication",flush=True)
        service.gate.clear()
        service.delay=False
        service.hold=True
        inflight=phone.api("reminder",change=proposal(chosen,"once"))
        wait(lambda:len(service.calls)==2,timeout=24)
        host.stop()
        service.gate.set()
        host.start()
        wait(lambda:get(inflight)["paused"])
        assert not get(inflight).get("running") and notices()[0]["brief"]["failed"]
        assert len(service.calls)==2 and len(service.queries)==3
        host.api("configure",input=dict(service=src,key="rotated"))
        assert get(item)["paused"]
        print("PASS an interrupted model call does not replay on restart, changing search credentials revokes future calls",flush=True)


if __name__=="__main__":
    helpers["suite"](exercise)
