"""End-to-end temporary Files service, with no vendor traffic."""
import argparse
import base64
import contextlib
import json
from email.parser import BytesParser
from email.policy import default
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import tempfile
import threading
import uuid

from test_device import Device, wait


class Service(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, data, status=200):
        try:
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(json.dumps(data, ensure_ascii=False).encode())
        except ConnectionError:
            pass

    def do_POST(self):
        raw = self.rfile.read(int(self.headers['Content-Length']))
        assert self.headers["Authorization"] == "Bearer local-only"
        if self.path == "/files":
            msg=BytesParser(policy=default).parsebytes(
                b"Content-Type: " + self.headers['Content-Type'].encode()+ b"\r\n\r\n" + raw)
            parts={p.get_param("name", header="content-disposition"): p for p in msg.iter_parts()}
            assert list(parts)==["purpose","expires_after[anchor]","expires_after[seconds]","file"]
            purpose=parts["purpose"].get_payload()
            assert parts["expires_after[anchor]"].get_payload()=="created_at"
            duration=int(parts["expires_after[seconds]"].get_payload())
            assert duration>=3600
            data=parts["file"].get_payload(decode=True)
            name=parts["file"].get_filename()
            assert name.startswith("pa-")
            tag="file-api-test"+str(len(self.server.uploads))
            self.server.uploads.append((tag,data,purpose,duration))
            if b"simulate-bad-id" in data:
                tag="../other-file"
            self.reply(dict(id=tag,object="file",bytes=len(data),filename=name,purpose=purpose))
        else:
            assert self.path=="/v1/chat/completions", self.path
            body=json.loads(raw)
            self.server.calls.append(body)
            if self.server.hold:
                self.server.release.wait(10)
            self.reply({"choices":[{"message":{"role":"assistant", "content":"读取成功"},
                                   "finish_reason":"stop"}]})

    def do_DELETE(self):
        assert self.headers["Authorization"]=="Bearer local-only"
        assert self.path.startswith("/files/file-api-test")
        tag=self.path.split("/")[-1]
        self.server.deleted.append(tag)
        self.reply(dict(id=tag,deleted=True))


def upload(name,data):
    return dict(name=name,mime="",data=base64.b64encode(data).decode(),shared=False)


def exercise(root, exe, server):
    owner,phone=[Device(root/n,exe) for n in ("owner","phone")]
    with contextlib.ExitStack() as stack:
        for d in [owner,phone]:
            stack.callback(d.stop)
            d.start()
        owner.manage("host", name="主设备", ip="127.0.0.1")
        phone.pair(owner,"手机")
        endpoint=f"http://127.0.0.1:{server.server_port}/v1"
        service=owner.api("configure",input={"service":dict(name="DeepSeek",api="deepseek",
            endpoint=endpoint,models=[dict(id="deepseek-flash",images=True)]),"key":"local-only"})
        choice=phone.api("overview")["defaults"]
        project=owner.api("create",kind="project",title="光学")["id"]
        source=b"header1,header2\n" + b"0.1,0.5\n"*300000
        old=owner.api("upload",space=project, files=[dict(upload("测量.csv",source),shared=True)])[0]
        scope=dict(service=service["id"],model="deepseek-flash",endpoint=endpoint,uploads=[],references=[])
        ref=dict(id=old["id"],version=old["version"],title=old["name"],url="",via=[])
        def request(**changes):
            return dict(dict(request=str(uuid.uuid4()),text="请检查",space=project,choice=choice),**changes)
        def send(params):
            return phone.api("send",input=params)["answer"]
        def message(key):
            return next((m for m in owner.api("thread",id=project)["messages"] if m["id"]==key and
                         m["phase"] not in {"pending","running"}),None)
        first=send(request(references=[ref]))
        wait(lambda:message(first))
        assert not server.uploads and len(server.calls)==1
        for stale in [dict(scope,endpoint="https://wrong.invalid",references=[0]),
                      dict(scope,references=[1]),dict(scope,uploads=[0]),
                      dict(scope,references=[0,0])]:
            try:
                send(request(references=[ref], parse_originals=stale))
                raise AssertionError("stale or ambiguous parsing grant accepted")
            except RuntimeError as e:
                assert "422" in str(e),e
        assert not server.uploads and len(server.calls)==1
        print("PASS no default original transfer, wrong service, invalid input and duplicate rejected")

        params=request(references=[ref],uploads=[upload("不用传.txt",b"not-granted")],
                       parse_originals=dict(scope,references=[0]))
        answer=send(params)
        assert send(params)==answer
        result=wait(lambda:message(answer))
        assert result["phase"]=="complete",result
        wait(lambda:len(server.deleted)==1)
        assert server.uploads==[("file-api-test0",source,"user_data",3600)]
        assert server.deleted==["file-api-test0"]
        assert {"type":"file","file_id":"file-api-test0"} in server.calls[-1]["messages"][-1]["content"]
        assert "file-api-test0" not in json.dumps(result)
        assert result["details"]["activity"][-1]["success"]
        print("PASS exact 2 MiB+ original version streamed, grant scoped, reference and cleanup")

        answer=send(request(text="接着说"))
        assert wait(lambda:message(answer))["phase"]=="complete"
        assert len(server.uploads)==1 and "file-api-" not in json.dumps(server.calls[-1])
        print("PASS later messages cannot reuse upload grants or file handles")

        answer=send(request(uploads=[upload("错误.txt",b"simulate-bad-id")],
            parse_originals=dict(scope,uploads=[0])))
        assert wait(lambda:message(answer))["phase"]=="failed"
        assert len(server.deleted)==1 and len(server.calls)==3
        print("PASS invalid service reply never becomes a URL or a model input")

        data=b"%PDF-1.7\n% synthetic original\n%%EOF\n"
        answer=send(request(uploads=[upload("说明.pdf",data)],
            parse_originals=dict(scope,uploads=[0]),goal=dict(calls=6,minutes=480)))
        result=wait(lambda:message(answer))
        assert result["phase"]=="complete",result
        assert server.uploads[-1]==("file-api-test2",data,"rich_layout_recognition",29700)
        wait(lambda:"file-api-test2" in server.deleted)
        assert {"type":"file","file_id":"file-api-test2"} in server.calls[-1]["messages"][-1]["content"]
        print("PASS layout mode, finite expiry for long goal and release at completion")

        server.hold=True
        answer=send(request(uploads=[upload("撤回.txt",b"hold until stopped")],
            parse_originals=dict(scope,uploads=[0])))
        wait(lambda:len(server.calls)==5)
        owner.api("stop",id=answer)
        wait(lambda:"file-api-test3" in server.deleted)
        server.release.set()
        assert message(answer)["phase"]=="stopped"
        print("PASS cross-device cancellation releases the temporary provider file")


if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("executable",type=Path)
    with ThreadingHTTPServer(("127.0.0.1",0),Service) as s:
        s.calls,s.uploads,s.deleted=[],[],[]
        s.hold=False
        s.release=threading.Event()
        threading.Thread(target=s.serve_forever,daemon=True).start()
        try:
            with tempfile.TemporaryDirectory(prefix="pa-originals-") as temp:
                exercise(Path(temp),parser.parse_args().executable,s)
        finally:
            s.release.set()
            s.shutdown()
