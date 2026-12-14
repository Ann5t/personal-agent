"""Exercise a real hub, a paired client and a deterministic local model.
No outside services, private accounts, devices or model keys are needed.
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
upload = fixture["upload"]
replay = fixture["replay"]


def exercise(root, exe, server):
    owner, peer = [Device(root / n, exe) for n in ("owner", "client")]
    with contextlib.ExitStack() as stack:
        for d in (owner, peer):
            stack.callback(d.stop)
            d.start()
        owner.manage("host", name="主设备", ip="127.0.0.1")
        peer.pair(owner, "手机")
        for api in ("deepseek", "chat", "responses"):
            service = owner.api("configure", input={"service": dict(name=api, api=api,
                endpoint=f"http://127.0.0.1:{server.server_port}", models=[dict(id=api, images=True)]),
                "key": "goal-test"})
            choice = dict(peer.api("overview")["defaults"], service=service["id"], model=api, web="off")
            space = owner.api("create", kind="project", title=api)
            project = space["id"]
            owner.api("edit", id=project, revision=space["revision"],
                      edit={"op": "instructions", "instructions": "请用中文写作 QH-368"})
            docs = owner.api("upload", space=project, files=[
                upload("记录.xyz", b"X" * 433333 + "SJ-418".encode())])
            assert len(docs) == 1

            def start(text, calls=6):
                return peer.api("send", input=dict(text=text, space=project,
                    choice=choice, allow_service=True, request=str(uuid.uuid4()),
                    goal=dict(calls=calls, minutes=5)))["answer"]

            def goal():
                return owner.api("goal", message=answer)

            def message():
                return next(m for m in peer.api("thread", id=project)["messages"] if m["id"] == answer)

            def script(actions, final="任务已完成", pause=False):
                server.calls = []
                server.actions = actions
                server.answer = final
                server.gate = threading.Event() if pause else None

            def write(name, content):
                return "write_file", dict(path=name, content=content, append=False, deliver=True)

            path = "中文说明.txt"
            script([fixture["plan_entry"]("记录.xyz", start=433333),
                    write(path, "完成核对 SJ-418")])
            answer = start("核对第 433334 个字符并写一份说明", 3)
            wait(lambda: goal()["progress"]["state"] == "done")
            first = message()["details"]
            assert len(server.calls) == first["model_calls"] == 3
            assert first['usage'] == dict(reports=3, input=327, output=126, cached=39, reasoning=66), first.get('usage')
            assert "QH-368" in replay(server.calls[0])
            assert "SJ-418" not in replay(server.calls[0]) and "SJ-418" in replay(server.calls[1])
            assert first["files"][0]["title"] == path and len(first["activity"]) == 2, first
            assert goal()["progress"]["used"] == 3 and goal()["steps"][0]["calls"] == 3
            print("PASS", api, "original after 433k, project instructions, file and tool use counted")

            draft = "草稿A.md"
            script([write(draft, "只在工作区 x865")], pause=True)
            answer = start("撰写一份说明")
            wait(lambda: len(server.calls) == 2)
            assert not message()["details"]["files"]
            owner.stop()
            server.gate.set()
            owner.start()
            wait(lambda: goal()["progress"]["state"] == "paused")
            assert not message()["details"]["files"]
            script([("read_work_file", dict(path=draft, start=0)),
                    ("mark_delivery", dict(path=draft, deliver=True))])
            peer.api("adjust_goal", message=answer, revision=goal()["progress"]["revision"],
                     change={"action":"resume", "extra":0})
            wait(lambda: goal()["progress"]["state"] == "done")
            assert "只在工作区 x865" in replay(server.calls[1])
            assert len(server.calls)==3 and goal()["progress"]["used"]==5
            assert [f["title"] for f in message()["details"]["files"]] == [draft]
            print("PASS", api, "restart, explicit resume, checked draft and exactly one delivery")

            script([write("已撤回.md", "不能交付")], final=json.dumps(
                {"action":"ask", "question":"请选择长度"}))
            answer = start("先写一版再问我")
            wait(lambda: goal()["progress"]["state"] == "paused")
            peer.api("adjust_goal", message=answer, revision=goal()["progress"]["revision"],
                     change={"action":"guide", "text":"旧的不用了，改成交付新文档"})
            script([write("新文档.md", "已更新")])
            peer.api("adjust_goal", message=answer, revision=goal()["progress"]["revision"],
                     change={"action":"resume","extra":0})
            wait(lambda: goal()["progress"]["state"] == "done")
            assert [f["title"] for f in message()["details"]["files"]] == ["新文档.md"]
            assert "已撤回.md" in replay(server.calls[0])
            print("PASS", api, "amended goal excludes old drafts from automatic delivery")

            script([write("不交付.md", "不交付"), ("read_work_file",dict(path="",start=0)),
                    write("不该写入.md", "不交付")])
            answer=start("不要超出额度",3)
            wait(lambda: goal()["progress"]["state"] == "paused")
            assert len(server.calls) == 3 and goal()["progress"]["used"] == 3
            assert not message()["details"]["files"]
            print("PASS", api, "non-compliant model cannot overrun call limit or publish pending files")


if __name__ == "__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("executable", type=Path)
    with ThreadingHTTPServer(("127.0.0.1", 0),fixture["Provider"]) as provider:
        threading.Thread(target=provider.serve_forever, daemon=True).start()
        try:
            with tempfile.TemporaryDirectory(prefix="pa-goal-tools-") as temp:
                exercise(Path(temp),parser.parse_args().executable,provider)
        finally:
            provider.shutdown()
