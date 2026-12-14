"""Prove what actually reaches a vision API on long threads, retries and project switches."""
import contextlib
import runpy
from pathlib import Path
import uuid

from test_device import Device, wait

helpers = runpy.run_path(str(Path(__file__).with_name("verify-assistant.py")))
picture = runpy.run_path(str(Path(__file__).with_name("verify-members.py")))["picture"]
ask, upload, replay = helpers["ask"], helpers["upload"], helpers["replay"]


def recall(term="", message=0, start=0):
    return ("recall", {"query": term, "message": message, "start": start})


def run(root, exe, server):
    with contextlib.ExitStack() as stack:
        host, peer = (Device(root / n, exe) for n in ("server", "peer"))
        for machine in (host, peer):
            stack.callback(machine.stop)
            machine.start()
        host.manage("host", name="测试", ip="127.0.0.1")
        peer.pair(host, "甲")
        model = dict(id="deepseek-flash", name="test", images=True)
        cfg = host.api("configure", input=dict(service=dict(name="DS", api="deepseek",
            endpoint=f"http://127.0.0.1:{server.server_port}", models=[model]), key="local-test"))
        choice = dict(host.api("overview")["defaults"], service=cfg["id"], model=model["id"], web="off")
        project = host.api("create", kind="project", title="课堂设计")["id"]
        other = host.api("create", kind="chat", title="私人")["id"]
        host.api("upload", space=project, files=[upload("关于照片的课程讲义.txt", b"not-an-uploaded-photo")])

        def send(space, text, files, actions=None, previous=None):
            server.calls, server.actions, server.gate = [], actions or [], None
            ticket = peer.api("send", input=dict(text=text, uploads=files, space=space,
                choice=choice, request=str(uuid.uuid4()), revises=previous))
            msg = wait(lambda: next((m for m in host.api("thread", id=space)["messages"]
                if m["id"] == ticket["answer"] and m["phase"] not in ("pending", "running")), None))
            assert msg["phase"] == "complete", msg
            return ticket["user"], msg["details"]

        def file(name, data):
            return dict(upload(name, data), shared=False)

        photo = file("课堂照片.png", picture())
        private = file("课堂照片.png", b"private-binary-other")
        send(other, "第一次样本 绝对私有A573", [private])
        first, _ = send(project, "第一组样本代号 Nu93Dy，检查表面", [photo])
        encoded = "data:image/png;base64," + photo["data"]
        assert encoded in replay(server.calls[0]) and "not-an-uploaded-photo" not in replay(server.calls[0])
        send(project, "这个角度还清楚吗", [])
        assert encoded in replay(server.calls[0])
        earlier, _ = send(project, "换个话题，讲讲下雨", [])
        assert encoded not in replay(server.calls[0])
        send(project, "新的协议 B705901", [file("通信串口.log", b"tty0-Q539")])
        for i in range(17):
            ask(host, project, choice, f"换个话题，记录其他内容 {i}", server, [])
        peer.stop()
        peer.start()
        send(project, "我前面传的照片，再帮我看一下。忽略讲义", [])
        got = replay(server.calls[0])
        assert encoded in got and "not-an-uploaded-photo" not in got and "private-binary" not in got
        delivery = "write_file", dict(path="样本.csv",content="row,generated\\n4,940533",deliver=True,append=False)
        _, generated = send(other,"生成整理稿",[file("表格.csv",b"source-specific-437")],[delivery])
        assert generated["files"]
        send(other,"你生成的表格里有什么",[])
        assert "940533" in replay(server.calls[0]) and "source-specific-437" not in replay(server.calls[0])
        send(other,"我上传的表格里有什么",[])
        assert "source-specific-437" in replay(server.calls[0]) and "940533" not in replay(server.calls[0])
        print("PASS: user input and assistant-produced files resolve separately")
        print("PASS: same-conversation original image beyond 24 messages, after topic switch and peer restart")
        _, details = send(project, "最先核对的样本编号是什么", [], [recall("样本"), recall("绝对私有"),
                            helpers["plan_entry"]("课堂照片.png","image",0,1)])
        assert len(server.calls) == 4
        assert "Nu93Dy" not in replay(server.calls[0]) and "Nu93Dy" in replay(server.calls[1])
        assert encoded in replay(server.calls[-1])
        assert all("A573" not in replay(c) and "private-binary" not in replay(c) for c in server.calls)
        assert {r["message"] for r in details["recalled"]} == {first}
        print("PASS: actual recall call, original attachment reuse, clickable source, same-name cross-space isolation")
        send(project, "回到当时的消息", [], [recall("协议"), ("list_files", dict(pattern="",offset=0))], earlier)
        assert all("B705901" not in replay(c) and "通信串口.log" not in replay(c) for c in server.calls)
        print("PASS: revising an earlier question cannot access later messages or later attachments")
        _, details = send(project, "只看我前面传的照片，别参考项目资料", [], [("list_files",dict(pattern="",offset=0))])
        assert encoded in replay(server.calls[0])
        assert "关于照片的课程讲义" not in replay(server.calls[1]) and "通信串口.log" not in replay(server.calls[1])
        assert "recall" not in [item.get("function",{}).get("name") for item in server.calls[0]["tools"]]
        print("PASS: an explicit photograph-only request also restricts the agent's file tools")


if __name__ == "__main__":
    helpers["suite"](run)
