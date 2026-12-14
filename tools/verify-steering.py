"""Real paired clients, controlled model. Exercise commit boundaries and offline stops."""
import argparse
import contextlib
import json
import runpy
import tempfile
import threading
import uuid
from pathlib import Path

from test_device import Device, wait

base = runpy.run_path(str(Path(__file__).with_name("test-provider.py")))

class Provider(base["Fixture"]):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert body["model"] == "qa"
        text = body["messages"][-1]["content"]
        self.server.calls.append(text)
        if text.startswith("延迟"):
            self.server.release.wait(30)
        answer = json.dumps({"action": "ask", "question": "请确认地点"}) if "这项工作的记录" in text else "答复：" + text[:16]
        try:
            self.data({"choices":[{"message":{"role":"assistant","content":answer},"finish_reason":"stop"}]})
        except (BrokenPipeError,ConnectionResetError,ConnectionAbortedError):
            pass

def exercise(root, exe, provider):
    with contextlib.ExitStack() as stack:
        host, peer = [Device(root / n,exe) for n in ("host","peer")]
        for device in (host,peer):
            stack.callback(device.stop)
            device.start()
        host.manage("host",name="主设备",ip="127.0.0.1")
        peer.pair(host,"手机")
        host.api("configure",input={"service":{"name":"测试服务","api":"chat","endpoint":f"http://127.0.0.1:{provider.server_port}","models":[{"id":"qa"}]}})
        choice=peer.api("overview")["defaults"]
        space=host.api("create",kind="project",title="并行操作测试")["id"]
        def message(text, **fields):
            return dict({"text":text,"choice":choice,"space":space,"request":str(uuid.uuid4())},**fields)
        def send(text, **fields):
            return host.api("send",input=message(text,**fields))
        def state(sent):
            thread=host.api("thread",id=space,watch=[sent["answer"]])
            return next(item for item in thread["messages"]+thread.get("background",[]) if item["id"]==sent["answer"])
        def bad(op,**fields):
            try:
                peer.api(op,**fields)
                raise AssertionError("operation unexpectedly succeeded")
            except RuntimeError as e:
                assert "422" in str(e),e
        first=send("延迟交通")
        second=send("延迟住宿")
        wait(lambda:len(provider.calls)==2)
        change=message("调整交通",revises=first["user"],redirect=first["answer"])
        bad("send",input=dict(change,redirect=second["answer"]))
        bad("send",input=dict(change,choice=dict(choice,model="removed")))
        assert state(first)["phase"]==state(second)["phase"]=="running"
        reply=peer.api("send",input=change)
        assert host.api("send",input=change)==reply
        wait(lambda:state(reply)["phase"]=="complete")
        bad("send",input=dict(change,request=str(uuid.uuid4())))
        assert state(first)["phase"]=="stopped" and state(second)["phase"]=="running"
        assert len(provider.calls)==3
        print("PASS: failed or stale redirection cannot stop another answer, valid redirection commits once")
        for i in range(100):
            send(f"新消息{i}")
        def settled():
            return all(m["phase"]=="complete" for m in host.api("thread",id=space)["messages"])
        wait(settled)
        page=peer.api("thread",id=space)
        assert page["has_earlier"] and len(page["messages"])==200
        assert [x["id"] for x in page["background"]]==[second["user"],second["answer"]]
        earlier=peer.api("thread",id=space,before=page["messages"][0]["id"])
        assert len(earlier["messages"])==6 and not earlier.get("background")
        def queue(sent,**action):
            return peer.api("queue_interrupt",request={"id":sent["answer"],"label":"测试工作","action":action})
        def receipt():
            return next((e for e in peer.api("interrupts") if e.get("receipt")),None)
        def clear():
            item=wait(receipt)
            peer.api("ack_interrupt",key=item["key"])
            assert not peer.api("interrupts")
            return item["receipt"]
        bad("queue_interrupt",request={"id":second["answer"],"label":"不能批准","action":{"kind":"allow"}})
        queue(second,kind="answer")
        assert "已停止" in clear()
        assert state(second)["phase"]=="stopped"
        provider.release.set()
        queue(reply,kind="answer")
        assert "已经结束" in clear()
        assert state(reply)["phase"]=="complete"
        print("PASS: 200-message window keeps background controls, history cursor and late completed result")
        work=send("等待地点",goal={"minutes":5,"calls":5})
        def progress():
            return host.api("goal",message=work["answer"])["progress"]
        wait(lambda:progress()["state"]=="paused")
        before=progress()["revision"]
        host.api("adjust_goal",message=work["answer"],revision=before,change={"action":"guide","text":"在上海"})
        assert progress()["revision"]!=before
        queue(work,kind="end",revision=before)
        assert "未确认停止" in clear() and progress()["state"]=="paused"
        assert not peer.api("stop",id=work["answer"],ordinary=True)
        print("PASS: stale work revision and ordinary controls cannot interrupt a newer goal")
        rev=progress()["revision"]
        host.stop()
        queued=queue(work,kind="end",revision=rev)
        assert not queued[0].get("receipt")
        assert queued==queue(work,kind="end",revision=rev)
        peer.api("ack_interrupt",key=queued[0]["key"])
        assert peer.api("interrupts")==queued
        peer.stop()
        peer.start()
        assert peer.api("interrupts")==queued
        host.start()
        assert "停止后续工作" in clear()
        assert progress()["state"]=="stopped"
        assert state(reply)["phase"]=="complete"
        print("PASS: disconnected device and host restart, deduplicated stop, receipt preserved, completed result unchanged")

if __name__=="__main__":
    p=argparse.ArgumentParser()
    p.add_argument("executable",type=Path)
    server=base["ThreadingHTTPServer"](("127.0.0.1",0),Provider)
    server.release,server.calls=threading.Event(),[]
    threading.Thread(target=server.serve_forever,daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="pa-steer-") as temp:
            exercise(Path(temp),p.parse_args().executable,server)
    finally:
        server.release.set()
        server.shutdown()
        server.server_close()
