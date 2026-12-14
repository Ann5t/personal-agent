"""Two isolated devices, a synthetic model/search engine, optional public samples.
No login, user files, API subscriptions or persistent settings are used.
"""
import argparse
import contextlib
import json
from pathlib import Path
import runpy
import tempfile
import threading
import uuid
from http.server import ThreadingHTTPServer
from test_device import Device, wait

fixture = runpy.run_path(str(Path(__file__).with_name("verify-assistant.py")))
webpage = "https://example.com/"
document = "https://www.w3.org/WAI/ER/tests/xhtml/testfiles/resources/pdf/dummy.pdf"


class Model(fixture["Provider"]):
    def do_POST(self):
        if self.path != "/v1/search":
            return super().do_POST()
        self.server.terms.append(self.rfile.read(int(self.headers["Content-Length"])))
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(json.dumps({"results": [
            {"url": webpage, "title": "Outside sample", "content": "snippet only"}]}).encode())


def examine(root, exe, server, live):
    with contextlib.ExitStack() as stack:
        host, phone = [Device(root/n, exe) for n in ["host","phone"]]
        for d in [host,phone]:
            stack.callback(d.stop)
            d.start()
        host.manage("host",name="主设备",ip="127.0.0.1")
        phone.pair(host,"小屏")
        url = f"http://127.0.0.1:{server.server_port}"
        def configure(api, suffix, models):
            return phone.api("configure", input={"service": {"name":api,"api":api,
                "endpoint":url+suffix,"models":models}, "key":"test" if models else ""})["id"]
        configure("chat","",[{"id":"local"}])
        source=configure("searxng","/v1",[])
        selected=phone.api("overview")["defaults"]
        space=phone.api("create",kind="project",title="公开的网页")["id"]
        server.calls, server.terms, server.gate=[],[],None
        def ask(text, actions=None, **options):
            server.calls.clear()
            server.actions=actions or []
            request=dict(choice=selected,text=text,space=space,request=str(uuid.uuid4()),**options)
            answer=phone.api("send",input=request)["answer"]
            def finished():
                return next((m for m in host.api("thread",id=space)["messages"]
                             if m["id"]==answer and m["phase"] not in ["running","pending"]),None)
            row=wait(finished, timeout=100)
            assert row["phase"]=="complete",row["details"]["error"]
            return row["details"]
        for invalid in ["https://127.0.0.1/","https://example.com/?token=private"]:
            try:
                ask("请打开 "+invalid, more_sources=[source],read_links=True)
            except RuntimeError as exc:
                assert "公开 HTTPS" in str(exc),exc
            else:
                raise AssertionError("private destination reached a model")
            assert not server.calls and not server.terms
        ask("不要联网，看看这个链接 "+webpage)
        assert "open_page" not in str(server.calls[0].get("tools"))
        forbidden=("open_page",dict(url="https://unrequested.example.org/other",start=0))
        r=ask("多查几家，搜索公开样例",[forbidden], more_sources=[source],public_query="公开样例")
        assert len(server.terms)==1 and not r["activity"][-1]["success"]
        assert "只能核对此次" in fixture["replay"](server.calls[-1])
        assert all(not c.get("opened_at") for c in r["citations"])
        assert host.api("thread",id=space)["space"]["defaults"]["web"]=="off"
        print("PASS: one-turn search, no permission from arbitrary model URLs, original settings restored")
        if not live:
            return
        phone.api("public_dns", expected="system",chosen="cloudflare")
        read=("open_page",dict(url=webpage,start=0))
        r=ask("多查几家，搜索公开样例",[read], more_sources=[source],public_query="公开样例")
        assert "example domain" in fixture["replay"](server.calls[-1]).lower(),r["activity"]
        assert len(r["citations"])==1 and r["citations"][0].get("opened_at")
        assert r["citations"][0]["via"]==[source]
        print("PASS: original HTML retrieved by selected-result tool, one source and host read receipt")
        r=ask("请核对两个链接 "+webpage+" 和 "+document, more_sources=[source],read_links=True)
        data=fixture["replay"](server.calls[0]).lower()
        assert len([c for c in r["citations"] if c.get("opened_at")])==2,r["activity"]
        assert "dummy" in data and "example domain" in data
        assert len(server.terms)==2 and not r["checks"]
        print("PASS: original PDF and HTML read on the host without sending any URL to search providers")


if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("executable",type=Path)
    parser.add_argument("--live",action="store_true",help="Fetch example.com and W3C sample with Cloudflare DNS")
    args=parser.parse_args()
    with ThreadingHTTPServer(("127.0.0.1",0),Model) as server:
        threading.Thread(target=server.serve_forever,daemon=True).start()
        try:
            with tempfile.TemporaryDirectory() as tmp:
                examine(Path(tmp),args.executable,server,args.live)
        finally:
            server.shutdown()
