"""Open and continue work on a versioned directory from two paired devices."""
from __future__ import annotations

import base64
import contextlib
import io
from pathlib import Path
import runpy
import zipfile
from concurrent.futures import ThreadPoolExecutor

from test_device import Device


base = runpy.run_path(str(Path(__file__).with_name("verify-assistant.py")))
ask, upload = base["ask"], base["upload"]
IMAGE = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/w8AAgMBAWH9PzsAAAAASUVORK5CYII=")


def tree(malformed=False):
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("docs/说明.md", "# 接线说明\n".encode())
        archive.writestr("src/__init__.py", b"")
        archive.writestr("src/chart.py", b"def height(n):\n    return n * 0\n")
        archive.writestr("src/pixel.png", IMAGE)
        archive.writestr("tmp.txt", b"remove me")
        archive.writestr("backup/", b"")
        info = zipfile.ZipInfo("bin/start.sh")
        info.create_system = 3
        info.external_attr = 0o100755 << 16
        archive.writestr(info, b"#!/bin/sh\nexit 0\n")
        archive.writestr("data.bin", b"\x00\xff" * 700000)
        if malformed:
            archive.writestr("../escape", b"invalid")
    return buf.getvalue()


def exercise(root, exe, server):
    with contextlib.ExitStack() as stack:
        host, phone = (Device(root / n, exe) for n in ("host", "phone"))
        for app in (host, phone):
            stack.callback(app.stop)
            app.start()
        host.manage("host", name="主设备", ip="127.0.0.1")
        phone.pair(host, "手机")
        host.manage("executor", enabled=True, workspace="")
        host.manage("auto_checks", enabled=True)
        host.api("configure", input={"service": {"name": "测试模型", "api": "chat",
                 "endpoint": f"http://127.0.0.1:{server.server_port}", "models": [{"id": "qa"}]}})
        choice = phone.api("overview")["defaults"]
        space = phone.api("create", kind="project", title="程序测试")["id"]
        original = tree()
        doc, bad = phone.api("upload", space=space, files=[
            upload("例子.zip", original), upload("坏副本.zip", tree(True))])
        def call(*actions):
            reply = ask(phone, space, choice, "更新程序并验证", server, list(actions))
            assert reply["phase"] == "complete", reply["details"]
            return reply
        def get(identifier, version):
            desc = phone.api("content", id=identifier, version=version, download=True)
            if not desc["chunked"]:
                return base64.b64decode(desc["data"])
            size = desc["document"]["size"]
            return b"".join(base64.b64decode(phone.api("read_part", id=identifier, version=version, offset=offset,length=min(1048576,size-offset)))
                for offset in range(0,size,1048576))

        opened = "open_folder", dict(file="例子.zip")
        edit = "edit_file", dict(file="src/chart.py", before="return n * 0",
                                  after="return n * 2", reason="修正高度换算")
        actions = (opened,
            ("find_work_files", dict(query="height", offset=0)),
            ("read_work_file", dict(path="docs/说明.md", start=0)),
            edit,
            ("remove_work_file", dict(path="tmp.txt", reason="废弃临时文件")),
            ("write_file", dict(path="test.py", content="from src.chart import height\nassert height(3)==6\n", append=False, deliver=True)),
            ("write_file", dict(path="scratch.tmp", content="scratch-only", append=False, deliver=False)),
            ("run_python", dict(inputs=[], code="import test;print('TESTED',test.height(3))")))
        reply = call(*actions)
        steps = reply["details"]["activity"]
        assert len(steps)==len(actions) and all(s["success"] for s in steps), steps
        assert "TESTED 6" in steps[-1]["check"]["output"], steps
        assert "接线说明" in base["replay"](server.calls[3])
        assert "src/chart.py" in base["replay"](server.calls[2])
        change, = reply["details"]["changes"]
        assert change["original"]["id"] == doc["id"] and change["accepted"] is None
        new_id = change["candidate"]["id"]
        assert get(doc["id"], 1) == original
        data = get(new_id,1)
        with zipfile.ZipFile(io.BytesIO(data)) as z, zipfile.ZipFile(io.BytesIO(original)) as before:
            assert z.testzip() is None
            assert set(z.namelist()) == (set(before.namelist()) - {"tmp.txt"}) | {"test.py"}
            for name in before.namelist():
                if name not in ("tmp.txt", "src/chart.py"):
                    assert z.read(name) == before.read(name), name
            assert b"n * 2" in z.read("src/chart.py")
            assert z.getinfo("bin/start.sh").external_attr >>16 & 0o111 == 0o111
            stats = phone.api("inspect", id=new_id, version=1, input=dict(mode="folder"))
            assert {e["name"] for e in stats} == {n.rstrip("/") for n in z.namelist()}
        print("PASS folder copy, binary, empty dir, exact bytes, executable flag, isolated multi-file test")
        action=dict(message=reply["id"],candidate=new_id,base=1)
        with ThreadPoolExecutor(2) as pool:
            approved=list(pool.map(lambda d:d.api("accept_change", **action),(host,phone)))
        assert {v["version"] for v in approved} == {2}
        assert get(doc["id"],1)==original and get(doc["id"],2)==data
        second=call(opened,("read_work_file",dict(path="src/chart.py",start=0)))
        assert not second["details"]["files"] and "n * 2" in base["replay"](server.calls[-1])
        print("PASS two approvals create one chunked revision, reopen latest from same thread")
        result=call(("open_folder",dict(file=bad["name"])))
        assert not result["details"]["activity"][0]["success"]
        assert not result["details"]["files"]
        print("PASS path conflict does not silently drop files or change originals")


if __name__ == "__main__":
    base["suite"](exercise)
