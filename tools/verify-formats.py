"""Cross-client conversation attachments. Never calls a live model or reads private files.

The default set uses only the standard library. Add --office to exercise
files authored with python-docx, python-pptx, openpyxl, xlwt and odfpy.
"""
import argparse
import base64
import contextlib
import io
import json
import os
import tarfile
import tempfile
import threading
import uuid
import zipfile
from email.message import EmailMessage
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from test_device import Device, wait


class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        assert self.path == "/chat/completions"
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.seen.append(body)
        result = json.dumps({"choices": [{"message": {"content": "ok"}, "finish_reason": "stop"}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(result)))
        self.end_headers()
        self.wfile.write(result)


def files(office):
    sample = "光谱记录 R8N-AC4"
    for ext in ["zmx", "tsx", "m", "vue", "f90", "bat", "log", "md", "txt", "toml", "yaml", "tex", "svg"]:
        yield "记录." + ext, sample.encode(), sample
    yield "README", sample.encode(), sample
    yield "测量.tsv", (sample + "\t10.8\t20").encode("utf-16"), sample
    yield "光学.dat", sample.encode("gbk"), sample
    yield "变动.csv", sample.encode("utf-8-sig"), sample
    yield "记录.rtf", b"{\\rtf1\\ansi FileReading77\\par}", "FileReading77"
    mail = EmailMessage()
    mail["From"] = "author@example.invalid"
    mail["Subject"] = "Testing"
    mail.set_content("MeetingRoom451")
    yield "会议.eml", mail.as_bytes(), "MeetingRoom451"
    for ext in ["zip", "tar", "tar.gz"]:
        f = io.BytesIO()
        if ext == "zip":
            with zipfile.ZipFile(f, "w", zipfile.ZIP_DEFLATED) as a:
                a.writestr("src/index.ts", sample)
                a.writestr("../../must-not-extract.txt", "Escaped42")
        else:
            with tarfile.open(fileobj=f, mode="w:gz" if ext.endswith("gz") else "w:") as a:
                m = tarfile.TarInfo("folder/code.rs")
                m.size = len(sample.encode())
                a.addfile(m, io.BytesIO(sample.encode()))
        yield "工程." + ext, f.getvalue(), sample
    if not office:
        return
    import docx
    import pptx
    import openpyxl
    import xlwt
    from odf.opendocument import OpenDocumentText
    from odf.text import P

    def saved(doc):
        f = io.BytesIO()
        doc.save(f)
        return f.getvalue()

    d = docx.Document()
    d.add_heading("课堂笔记", level=1)
    d.add_paragraph(sample)
    d.add_table(rows=1, cols=2).cell(0, 0).text = "材料型号"
    yield "笔记.docx", saved(d), sample
    x = openpyxl.Workbook()
    x.active.append(["原始测量", 8.5])
    x.create_sheet("第二组").append(["材料", "SecondTab928"])
    yield "计算.xlsx", saved(x), "SecondTab928"
    x = xlwt.Workbook()
    x.add_sheet("第一页").write(0, 0, "OldSheet34")
    yield "早期表格.xls", saved(x), "OldSheet34"
    p = pptx.Presentation()
    p.slides.add_slide(p.slide_layouts[0]).shapes.title.text = "第 1 张"
    p.slides.add_slide(p.slide_layouts[1]).shapes.title.text = "SlideTwo914"
    yield "课件.pptx", saved(p), "SlideTwo914"
    d = OpenDocumentText()
    d.text.addElement(P(text=sample))
    yield "分析.odt", saved(d), sample


def run(exe, home, provider, office):
    owner = Device(home / "server", exe)
    phone = Device(home / "phone", exe)
    failures = []
    with contextlib.ExitStack() as stack:
        for d in (owner, phone):
            stack.callback(d.stop)
            d.start()
        owner.manage("host", name="工作室", ip="127.0.0.1")
        phone.pair(owner, "手机")
        owner.api("configure", input={"service": {"name": "test", "api": "chat",
            "endpoint": f"http://127.0.0.1:{provider.server_port}",
            "models": [{"id": "input-test", "images": True}]}, "key": ""})
        choice = owner.api("overview")["defaults"]

        def ask(d, question, items=()):
            request = dict(request=str(uuid.uuid4()), space=pid, choice=choice, text=question, uploads=list(items))
            sent = d.api("send", input=request)
            def answer():
                entries = owner.api("thread", id=pid)["messages"]
                return next((m for m in entries if m["id"] == sent["answer"] and m["phase"] not in {"pending", "running"}), None)
            msg = wait(answer, timeout=45)
            assert msg["phase"] == "complete", msg["details"]["error"]
            actual = provider.seen[-1]["messages"]
            return "\n".join(m["content"] for m in actual if isinstance(m["content"], str)
                             and m["content"].startswith("【应用资料】")), msg

        for i, (name, data, needle) in enumerate(files(office)):
            pid = owner.api("create", kind="project", title="附件" + str(i))["id"]
            upload = dict(name=name, mime="application/octet-stream", shared=False,
                          data=base64.b64encode(data).decode())
            initial, msg = ask(phone, "请读一下", [upload])
            cite = msg["details"]["citations"][0]
            content = phone.api("content", id=cite["id"], version=cite["version"], download=True)
            assert data == base64.b64decode(content["data"])
            again, _ = ask(owner, "这个具体是怎么写的？")
            if not all(needle in received and "Escaped42" not in received
                       for received in [content["text"], initial, again]):
                print("FAIL", name, content["document"]["mime"], repr(initial[:130]), repr(again[:130]))
                failures.append(name)
                continue
            print("PASS", name)
        assert not failures, failures


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("--office", action="store_true")
    args = parser.parse_args()
    with ThreadingHTTPServer(("127.0.0.1", 0), Model) as provider:
        provider.seen = []
        threading.Thread(target=provider.serve_forever, daemon=True).start()
        try:
            with tempfile.TemporaryDirectory(prefix="pa-formats-", dir=os.getenv("PA_LAB")) as home:
                run(args.exe, Path(home), provider, args.office)
        finally:
            provider.shutdown()
