"""Exercise real paired clients and assistant loops with disposable, metered model fixtures."""
import contextlib
import json
import runpy
import threading
import time
import uuid
from pathlib import Path

from test_device import Device, wait

helper = runpy.run_path(str(Path(__file__).with_name("verify-assistant.py")))


def exercise(root, exe, server):
    host, phone = (Device(root / name, exe) for name in ("host", "mobile"))
    with contextlib.ExitStack() as stack:
        for d in host, phone:
            stack.callback(d.stop)
            d.start()
        host.manage("host", name="主设备", ip="127.0.0.1")
        phone.pair(host, "掌上电脑")
        endpoint = f"http://127.0.0.1:{server.server_port}"
        def model(name, protocol):
            return host.api("configure", input={"service": {
                "name": name, "api": protocol, "endpoint": endpoint,
                "models": [{"id": name, "images": True}]}, "key": "loopback-only"})
        owner = model("primary", "deepseek")
        another = model("peer", "chat")
        choice = dict(phone.api("overview")["defaults"],service=owner["id"],model="primary",web="off")
        project = phone.api("create",kind="project",title="活动日程")["id"]
        host.api("upload",space=project,files=[helper["upload"]("notes.txt",b"Z"*128+b"inside-1276")])
        helper["ask"](phone,project,choice,"旧消息私有内容",server,[])
        review = ("review_in_parallel",dict(jobs=["核对时间","核对地点"]))
        def submit(actions, gate=False, **kw):
            server.calls=[]
            server.actions=actions
            server.gate=threading.Event() if gate else None
            return phone.api("send",input=dict(request=str(uuid.uuid4()),space=project,
                choice=choice,text="核对这两项",**kw))["answer"]
        def answer(answer_id):
            return next(m for m in host.api("thread",id=project)["messages"] if m["id"]==answer_id)
        def result(answer_id):
            return wait(lambda:answer(answer_id) if answer(answer_id)["phase"] not in ("pending","running") else None,timeout=20)
        def check_child(call):
            tools=json.dumps(call.get("tools",[]))
            assert all(t not in tools for t in ("run_python","write_file","edit_file",
                    "review_in_parallel","open_page","propose_","check_webpage","remove_work_file"))
        read=helper["plan_entry"]("notes.txt",start=128)
        current=submit([review,read],gate=True)
        try:
            wait(lambda:len(server.calls)==3)
            wait(lambda:any(r.get("result") for r in answer(current)["details"]["reviews"]))
            assert len(server.calls)==3
        finally:
            server.gate.set()
        rec=result(current)
        assert rec["phase"]=="complete" and rec["body"]=="核对完毕",rec
        d=rec["details"]
        assert d["model_calls"]==len(server.calls)==d["usage"]["reports"]==5,d
        assert sorted(r["calls"] for r in d["reviews"])==[1,2]
        assert all(not r["failed"] for r in d["reviews"])
        assert "inside-1276" in helper["replay"](server.calls[3])
        assert any(c["title"]=="notes.txt" for c in d["citations"]),d["citations"]
        for call in server.calls[1:4]:
            check_child(call)
        assert not any("private-test" in json.dumps(x) for x in [d,server.calls[1],server.calls[2]])
        print("PASS first worker blocked, second returned, independent original read and usage merged exactly once",flush=True)
        task=dict(service=another["id"],model="peer")
        grant=dict(service=another,model="peer",message_only=True)
        for invalid in (None,dict(grant,message_only=False),dict(grant,model="primary")):
            try:
                submit([review],worker=task,worker_access=invalid,message_only=True)
                raise AssertionError("grant not checked")
            except RuntimeError as err:
                assert "422" in str(err)
            assert not server.calls
        rec=result(submit([review],worker=task,worker_access=grant,message_only=True))
        assert rec["phase"]=="complete",rec
        assert [r["model"] for r in server.calls]==["primary","peer","peer","primary"]
        assert all("旧消息私有内容" not in helper["replay"](x) and "notes.txt" not in helper["replay"](x) for x in server.calls)
        for call in server.calls[1:3]:
            check_child(call)
            assert not call.get("tools"),call.get("tools")
        print("PASS exact secondary service consent required, this-message-only never sends history or project inputs",flush=True)
        rec=result(submit([review,("write_file",dict(path="private.txt",text="not allowed"))]))
        assert rec["phase"]=="complete" and len(server.calls)==4,rec
        assert sum(1 for r in rec["details"]["reviews"] if r["failed"])==1
        assert not rec["details"].get("files")
        assert "没有获得可用结果" in helper["replay"](server.calls[-1])
        print("PASS forbidden worker tool produces one failed check, preserves the other, never publishes files",flush=True)
        current=submit([review,read],gate=True)
        try:
            wait(lambda:len(server.calls)==3)
            assert host.api("stop",id=current)
        finally:
            server.gate.set()
        time.sleep(.6)
        assert result(current)["phase"]=="stopped" and len(server.calls)==3
        assert result(submit([],solo=True))["phase"]=="complete" and len(server.calls)==1
        assert "review_in_parallel" not in json.dumps(server.calls[0].get("tools"))
        print("PASS stop from another client prevents the pending read and final call, opt-out has no review tool",flush=True)


if __name__=="__main__":
    helper["suite"](exercise)
