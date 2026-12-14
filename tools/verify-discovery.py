"""Model-assisted discovery is opt-in, bounded, same service and revocable."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import argparse
import contextlib
import json
import runpy
import tempfile
import threading
import uuid
from urllib.parse import parse_qs

from test_device import Device, wait

base=runpy.run_path(str(Path(__file__).with_name("test-provider.py")))

class Server(base["Fixture"]):
    def do_POST(self):
        raw=self.rfile.read(int(self.headers["Content-Length"])).decode()
        if self.path=="/search":
            terms=parse_qs(raw)["q"][0]
            self.server.terms.append(terms)
            assert terms=="OpenCV 版本 发布"
            self.data({"results":[
                {"title":"OpenCV 2019 正式版", "url":"https://example.org/old","content":"旧新闻"},
                {"title":"OpenXYZ 发布新版本", "url":"https://example.org/mismatch","content":"兼容 OpenCV"},
                {"title":"OpenCV release notes","url":"https://example.org/new","content":"更新安装指南"},
                {"title":"OpenCV release notes","url":"https://example.org/repost","content":"更新安装指南"},
            ]})
            return
        request=json.loads(raw)
        lines=request["messages"]
        text=lines[-1]["content"]
        if "只返回 JSON 数组" in lines[0]["content"]:
            assert self.path=="/chat/completions" and not request.get("tools"),request
            batch=json.loads(text)
            self.server.batch.append(batch)
            self.server.gate.wait(15)
            answer=json.dumps([{"line":1,"name":"OpenCV","category":"release"},
                               {"line":1,"name":"Invented","category":"update"},
                               {"line":2,"name":"LookElsewhere","category":"release"}])
        else:
            answer="收到"
        self.data({"choices":[{"message":{"content":answer},"finish_reason":"stop"}]})

def run(root,exe,server):
    with contextlib.ExitStack() as stack:
        owner,phone=[Device(root/n,exe) for n in ("host","peer")]
        for d in (owner,phone):
            stack.callback(d.stop)
            d.start()
        owner.manage("host",name="样机",ip="127.0.0.1")
        phone.pair(owner,"同名设备")
        base_url=f"http://127.0.0.1:{server.server_port}"
        def add(name,kind="chat",suffix=""):
            return owner.api("configure",input={"service":{"name":name,"api":kind,
                "endpoint":base_url+suffix,"models":[{"id":"qa"}] if kind=="chat" else []},"key":"demo"})
        main=add("测试模型")
        other=add("另一家","chat","/not-authorized")
        source=add("搜索服务","searxng")
        choice=phone.api("overview")["defaults"]
        scope=phone.api("create",kind="project",title="相机调试")["id"]

        def submit(text,service=main,**extras):
            sent=phone.api("send",input=dict(text=text,space=scope,choice=dict(choice,service=service["id"]),
                request=str(uuid.uuid4()),allow_service=True,**extras))
            phase=lambda:owner.api("thread",id=scope)["messages"][-1]["phase"]
            wait(lambda: phase() not in ("running","pending"))
            assert phase()=="complete"
            return sent["user"]

        def edit(**changes):
            data=phone.api("inbox")
            policy=dict(data["policy"],**changes)
            phone.api("set_inbox",policy=policy,generation=data["generation"])
            return policy

        first="在等 OpenCV 新版本发布，想试试镜头标定"
        anchor=submit(first)
        submit("内部有一个 LookElsewhere 新版本")
        submit("只发这次给这个模型的讨论",message_only=True)
        submit("给其他模型提过的隐私以外的话题",other)
        submit("写给其他服务的技术方向",other)
        submit("讨论相机照片",quote="这个引用不能送出去")
        assert owner.api("check_inbox")==0 and not server.batch
        # Enabling only a search source never calls a model.
        edit(discovery_source=source["id"],discovery_history=True,daily=3,quiet_start=0,quiet_end=0)
        assert phone.api("check_inbox")==0 and not server.batch
        print("PASS: discovery defaults to local processing without an extra model call")

        policy=edit(topic_model={"service":main["id"],"model":"qa"},model_daily=2)
        assert phone.api("check_inbox")==1, (server.batch,server.terms,phone.api("inbox"))
        assert server.batch==[[{"line":1,"text":first}]],server.batch
        assert server.terms==["OpenCV 版本 发布"]
        box=phone.api("inbox")
        assert box["model_calls"]==1 and not box["model_failed"] and len(box["notices"])==1
        item=box["notices"][0]
        assert item["url"]=="https://example.org/new" and item["sources"][0]["message"]==anchor
        assert phone.api("check_inbox")==0 and len(server.batch)==1
        print("PASS: one literal topic, no invented or private query, stale and unrelated pages filtered")

        submit("请留意 OpenCV 算法包的版本更新")
        server.gate.clear()
        with ThreadPoolExecutor(max_workers=2) as pool:
            future=pool.submit(phone.api,"check_inbox")
            wait(lambda:len(server.batch)==2)
            phone.api("allow_inbox",space=scope,allow=False)
            assert phone.api("check_inbox")==0
            server.gate.set()
            assert future.result()==0
        assert not owner.api("inbox")["notices"] and not owner.api("inbox")["upcoming"]
        assert owner.api("inbox")["model_calls"]==2
        phone.api("allow_inbox",space=scope,allow=True)
        submit("我在研究 OpenCV 和相机标定的进展")
        owner.stop()
        owner.start()
        assert owner.api("check_inbox")==0 and len(server.batch)==2 and len(server.terms)==1
        print("PASS: exclusion invalidates in-flight review, the model budget survives a restart")
        owner.api("configure",input={"service":main,"key":"different-test-key"})
        assert not owner.api("inbox")["policy"].get("topic_model")
        print("PASS: new credentials revoke prior model discovery consent")

if __name__=="__main__":
    p=argparse.ArgumentParser()
    p.add_argument("executable",type=Path)
    server=base["ThreadingHTTPServer"](("127.0.0.1",0),Server)
    server.batch,server.terms,server.gate=[],[],threading.Event()
    server.gate.set()
    threading.Thread(target=server.serve_forever,daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="pa-review-") as tmp:
            run(Path(tmp),p.parse_args().executable,server)
    finally:
        server.gate.set()
        server.shutdown()
        server.server_close()
