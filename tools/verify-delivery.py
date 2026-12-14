"""Check atomic file delivery, stopping, stale bases and explicit acceptance."""
import base64
import contextlib
import io
import runpy
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import zipfile
from test_device import Device, wait


helper = runpy.run_path(str(Path(__file__).with_name("verify-assistant.py")))
ask, upload = helper["ask"], helper["upload"]


def test(root, exe, server):
    with contextlib.ExitStack() as stack:
        owner, mobile = (Device(root / n, exe) for n in ["host", "mobile"])
        for d in (owner, mobile):
            stack.callback(d.stop)
            d.start()
        owner.manage("host", name="主设备", ip="127.0.0.1")
        mobile.pair(owner, "手机")
        owner.api("configure", input={"service": {"name": "local", "api": "chat",
                  "endpoint": f"http://127.0.0.1:{server.server_port}",
                  "models": [{"id": "scripted"}]}, "key": ""})
        choice = owner.api("overview")["defaults"]
        space = owner.api("create", kind="project", title="草图")["id"]
        base = upload("label.md", b"colors: red\nother\n")
        doc, = mobile.api("upload", space=space, files=[base])
        edit = ("edit_file", dict(file="label.md", before="red", after="blue", reason="云图标记改成蓝色"))
        inspect = ("read_work_file", dict(path="label.md", start=0))
        msg = ask(mobile, space, choice, "使用蓝色", server, [edit, inspect])
        assert msg["phase"] == "complete", msg
        change, = msg["details"]["changes"]
        assert change["accepted"] is None
        assert "colors: blue" in helper["replay"](server.calls[-1])
        def get(did, version=None):
            return base64.b64decode(owner.api("content", id=did, version=version, download=True)["data"])
        assert get(doc["id"]) == b"colors: red\nother\n"
        assert get(change["candidate"]["id"]) == b"colors: blue\nother\n"
        action = dict(message=msg["id"], candidate=change["candidate"]["id"], base=1)
        with ThreadPoolExecutor(2) as pool:
            replies = list(pool.map(lambda d: d.api("accept_change", **action), (owner, mobile)))
        assert {r["version"] for r in replies} == {2}
        assert get(doc["id"], 1) == b"colors: red\nother\n"
        assert get(doc["id"]) == b"colors: blue\nother\n"
        print("PASS two approvals create only one new revision")
        second = ("edit_file", dict(file="label.md", before="blue", after="green", reason="改成绿色"))
        msg = ask(mobile, space, choice, "使用绿色", server, [second])
        assert msg["details"].get("changes"), (msg, helper["replay"](server.calls[-1])[-1200:])
        candidate = msg["details"]["changes"][0]["candidate"]["id"]
        owner.api("restore", id=doc["id"], base=2, version=1)
        try:
            mobile.api("accept_change", message=msg["id"], candidate=candidate, base=2)
            raise AssertionError("stale update accepted")
        except RuntimeError as exc:
            assert "新版本" in str(exc)
        assert get(doc["id"]) == b"colors: red\nother\n"
        assert get(candidate) == b"colors: green\nother\n"
        print("PASS restoring a previous version blocks stale edit and leaves the copy intact")
        review = dict(message=msg["id"], candidate=candidate, base=3)
        with ThreadPoolExecutor(2) as pool:
            responses = list(pool.map(lambda d: d.api("accept_change", **review), (owner, mobile)))
        assert {r["version"] for r in responses} == {4}
        assert get(doc["id"],3)==b"colors: red\nother\n"
        assert get(doc["id"])==b"colors: green\nother\n"
        print("PASS re-reviewed copy after restore adopted once, both originals retained")
        def write(path, content, deliver=True):
            return "write_file", dict(path=path, content=content, append=False, deliver=deliver)
        before = owner.api("files", space=space)
        mid, answer = ask(mobile, space, choice, "取消写入", server, [write("skip.md", "x")], pause=True)
        assert owner.api("stop", id=mid)
        server.gate.set()
        assert wait(answer)["phase"] == "stopped" and owner.api("files", space=space) == before
        print("PASS stopped draft never becomes a file")
        msg = ask(mobile, space, choice, "程序", server, [
            write("src/a.py", "print(2)"), write("README", "hello"),
            write("../wrong.txt", "no"), write("temp", "scratch", False)])
        assert msg["phase"] == "complete", msg
        links = msg["details"]["files"]
        assert len(links) == 1
        with zipfile.ZipFile(io.BytesIO(get(links[0]["id"]))) as z:
            assert sorted(z.namelist()) == ["README", "src/a.py"]
            assert z.read("src/a.py") == b"print(2)"
        print("PASS nested program output, unsafe paths blocked, scratch not published")


if __name__ == "__main__":
    helper["suite"](test)
