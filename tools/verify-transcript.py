"""Round-trip portable transcripts from a paired peer with versioned originals."""
import contextlib
import io
from pathlib import Path
import runpy
import urllib.error
import uuid
import zipfile

from test_device import Device, wait

helper = runpy.run_path(str(Path(__file__).with_name("verify-assistant.py")))
upload, ask = helper["upload"], helper["ask"]
lib = runpy.run_path(str(Path(__file__).with_name("verify-large-files.py")))
request, stage = lib["request"], lib["send"]


def run(root, exe, server):
    with contextlib.ExitStack() as stack:
        owner, peer = (Device(root / n, exe) for n in ["owner", "client"])
        for d in owner, peer:
            stack.callback(d.stop)
            d.start()
        owner.manage("host", name="样机", ip="127.0.0.1")
        peer.pair(owner, "导出端")
        cfg = owner.api("configure", input={"service": {"name": "测试", "api": "chat",
            "endpoint": f"http://127.0.0.1:{server.server_port}", "models": [{"id": "a", "name": "a"}]},
            "key": "test-key-do-not-export"})
        choice = dict(peer.api("overview")["defaults"], service=cfg["id"], model="a", web="off")
        other = owner.api("create", kind="project", title="不该导出")["id"]
        owner.api("upload", space=other, files=[upload("独立.txt", b"unrelated")])
        project = owner.api("create", kind="project", title="样品测量")["id"]
        binary, digest = stage(peer, owner, project, 2)
        docs = owner.api("upload", space=project, files=[
            upload("测试 记录.txt", b"first"), upload("删除.txt", b"deleted")
        ])
        peer.api("upload", space=project, files=[binary])
        server.calls, server.gate, server.actions = [], None, []
        sent = peer.api("send", input=dict(space=project, text="一开始", request=str(uuid.uuid4()),
            choice=choice, allow_service=True, uploads=[dict(upload("测试 记录.txt", b"attachment"),shared=False)],
            quote="这是一条引用", references=[dict(id=d["id"],version=1,title=d["name"]) for d in docs]))
        wait(lambda: next((m for m in peer.api("thread", id=project)["messages"] if m["id"] == sent["answer"]
                           and m["phase"] == "complete"), None))
        peer.api("revise", id=docs[0]["id"], base=1, file=upload("测试 记录.txt", b"second"))
        peer.api("delete_file", space=project, id=docs[1]["id"], base=1)
        for index in range(100):
            msg = ask(owner, project, choice, f"消息-{index:03}", server, [])
            assert msg["phase"] == "complete"
        assert peer.api("thread", id=project)["has_earlier"]

        def download(fmt="zip"):
            with request(peer, f"export/{project}/{fmt}") as r:
                data = r.read()
                assert int(r.headers["content-length"]) == len(data)
                return data

        def verify(raw):
            text = raw.decode()
            assert text.index("一开始") < text.index("消息-000") < text.index("消息-099")
            assert text.count("核对完毕") == 101 and "这是一条引用" in text
            assert "独立.txt" not in text and "test-key" not in text
            assert "已移除" in text and "第 1 版" in text and "第 2 版" in text
            return text

        verify(download("md"))
        with zipfile.ZipFile(io.BytesIO(download())) as z:
            assert z.testzip() is None
            text = verify(z.read("对话.md"))
            data = []
            assert len(z.namelist()) == 5, z.namelist()
            for name in z.namelist():
                if name != "对话.md":
                    assert f"(<{name}>)" in text and name.startswith("files/") and ".." not in name
                    data.append(z.read(name))
            assert sorted(data,key=len)[:3] == [b"first", b"second", b"attachment"]
            assert lib["sha256"](max(data,key=len)).hexdigest() == digest
        print("PASS: 202 messages, Markdown, ZIP, revisions, quote, duplicate names, chunks, removed and unrelated files")
        with zipfile.ZipFile(io.BytesIO(download("materials"))) as z:
            assert z.testzip() is None
            assert sorted(z.namelist()) == sorted(["测试 记录.txt", binary["name"]]), z.namelist()
            assert z.read("测试 记录.txt") == b"second"
            assert lib["sha256"](z.read(binary["name"])).hexdigest() == digest
        owner.api("upload", space=project, files=[upload("测试 记录.txt", b"third")])
        with zipfile.ZipFile(io.BytesIO(download("materials"))) as z:
            leaves = z.namelist()
            assert len(set(name.casefold() for name in leaves)) == len(leaves) == 3
            assert sorted(z.read(name) for name in leaves if name != binary["name"]) == [b"second", b"third"]
        print("PASS: current shared versions only, duplicate names distinct, original bytes intact")
        item = owner.api("thread", id=project)["space"]
        owner.api("edit", id=project, revision=item["revision"], edit={"op": "remove"})
        for fmt in ["zip", "materials"]:
            try:
                download(fmt)
            except urllib.error.HTTPError as e:
                assert e.code in {403, 404, 409}
                e.close()
            else:
                raise AssertionError("removed conversation exported")
        print("PASS: deleted conversations no longer accessible")


if __name__ == "__main__":
    helper["suite"](run)
