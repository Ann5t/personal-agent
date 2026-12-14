"""Exercise exact edits across storage, UTF-8 and streaming boundaries."""
import base64
import contextlib
import hashlib
import runpy
from pathlib import Path
from test_device import Device

ref = runpy.run_path(str(Path(__file__).with_name("verify-assistant.py")))
io = runpy.run_path(str(Path(__file__).with_name("verify-large-files.py")))
ask, replay, stage, download = ref["ask"], ref["replay"], io["stage"], io["download"]


def suite(base, exe, server):
    with contextlib.ExitStack() as stack:
        host, peer = (Device(base/p, exe) for p in ("host","tablet"))
        for d in (host, peer):
            stack.callback(d.stop)
            d.start()
        host.manage("host", name="读书",ip="127.0.0.1")
        peer.pair(host, "平板")
        host.api("configure",input={"service":{"name":"测试","api":"chat",
            "endpoint":f"http://127.0.0.1:{server.server_port}","models":[{"id":"qa"}]}})
        choice = peer.api("overview")["defaults"]
        space = peer.api("create", kind="project", title="大文本")["id"]
        block = 1024*1024
        name = "复核日志.txt"

        def upload(text):
            raw = text.encode()
            ticket = stage(peer,"start",size=len(raw))
            part, key = ticket["part"], ticket["id"]
            for i in range(0,len(raw),part):
                stage(peer,"append",id=key,offset=i,data=base64.b64encode(raw[i:i+part]).decode())
            file = dict(name=name,shared=True,mime="",staged=stage(peer,"finish",id=key))
            return peer.api("upload", space=space, files=[file])[0]["id"]

        def check(source,v,text):
            download(peer,source,v,hashlib.sha256(text.encode()).hexdigest())

        original = ("a"*(block-1)+"初始值\n"+("甲乙一二三四，继续记录\n"*125000)
                    + "尾标 Sample-Q102∇\n")
        source = upload(original)

        def edit(before,after):
            return "edit_file",dict(file=name,before=before,after=after,reason="校正")
        first = original.replace("初始值","起点和中间")
        second = first.replace("点和中间\n甲乙","点与末尾\n上次")
        final = second.replace("Q102∇","Q273∇")
        result = ask(peer,space,choice,"按要求更新复核日志",server,[
            edit("初始值","起点和中间"),
            edit("点和中间\n甲乙","点与末尾\n上次"),
            edit("Q102∇","Q273∇"),
            ("read_work_file",dict(path=name,start=block-4)),
            ("find_work_files",dict(query="Q273",offset=0))])
        assert result["phase"]=="complete",result
        assert all(a["success"] for a in result["details"]["activity"]), result["details"]["activity"]
        assert "起点与末尾" in replay(server.calls[4])
        assert "Sample-Q273" in replay(server.calls[5])
        copy, = result["details"]["changes"]
        target = copy["candidate"]["id"]
        assert copy["original"]["id"] == source
        check(source,1,original)
        check(target,1,final)
        peer.stop()
        peer.start()
        approved = peer.api("accept_change", message=result["id"],candidate=target,base=1)
        assert approved["version"]==2
        check(source,2,final)
        check(source,1,original)
        print("PASS cross-part replacements, mixed inserted/original text, search, review and exact approval")
        result = ask(peer,space,choice,"替换重复文本",server,[edit("继续记录","错误替换")])
        assert not result["details"].get("files") and not result["details"].get("changes")
        assert "唯一" in replay(server.calls[1]), result
        check(source,2,final)
        print("PASS ambiguous edits produce no candidate or truncated original")


if __name__ == "__main__":
    ref["suite"](suite)
