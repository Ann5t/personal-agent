"""Long-term memory and correction boundaries on two real loopback apps."""
import contextlib
import runpy
from pathlib import Path

from test_device import Device

helpers = runpy.run_path(str(Path(__file__).with_name("verify-assistant.py")))
backups = runpy.run_path(str(Path(__file__).with_name("verify-backup.py")))
ask, replay = helpers["ask"], helpers["replay"]


def run(root, exe, server):
    with contextlib.ExitStack() as stack:
        host, peer, new = (Device(root / n, exe) for n in ("server", "peer", "restore"))
        for machine in (host, peer, new):
            stack.callback(machine.stop)
            machine.start()
        host.manage("host", name="测试", ip="127.0.0.1")
        peer.pair(host, "手机")
        cfg = host.api("configure", input=dict(service=dict(
            name="DS", api="deepseek", endpoint=f"http://127.0.0.1:{server.server_port}",
            models=[dict(id="deepseek-flash", name="test", images=True)]), key="local-test"))
        choice = dict(host.api("overview")["defaults"], service=cfg["id"], model="deepseek-flash", web="off")
        here, other = (host.api("create", kind=x, title="实验")["id"] for x in ("project", "chat"))

        def send(space, text, actions=()):
            answer=ask(peer, space, choice, text, server, list(actions))
            assert answer["phase"] == "complete", answer
            return answer["details"], replay(server.calls[0])

        def remember(source, rev, text, personal=False, d=host):
            d.api("remember",input=dict(message=source,revision=rev,body=text,personal=personal))

        mark=send(here,"请记住：主样品标号 Cu5931")[0]["reply_to"]
        item, = host.api("memories",space=here)["items"]
        assert item["automatic"] and item["message"]==mark
        assert not host.api("memories",space=other)["items"]
        for i in range(14):
            send(here,"另一个短话题"+str(i))
        peer.stop()
        peer.start()
        details, content=send(here,"谈谈主样品")
        assert content.count("Cu5931")==1 and details["memories"]==[dict(message=mark,revision=1)]
        assert "Cu5931" not in send(other,"主样品")[1]
        print("PASS: explicit saved decision survives long history, another device restart and identical space titles")

        remember(mark,1,"主样品标号 Al430",d=peer)
        try:
            remember(mark,1,"来自另一台设备的旧内容")
            raise AssertionError("lost update")
        except RuntimeError as failure:
            assert "另一台" in str(failure)
        changed, content=send(here,"重新看标号",[("recall",dict(query="Cu5931",message=0,start=0))])
        assert "Al430" in content and "Cu5931" not in content and changed["memories"][0]["revision"]==2
        assert not changed.get("recalled")
        peer.api("pause_memory",space=here,pause=True)
        assert "Al430" not in send(here,"请记住：暂停期间不记录 FF97")[1]
        assert len(peer.api("memories")["items"])==1
        host.api("pause_memory",space=here,pause=False)
        remember(mark,2,"")
        assert not peer.api("memories",term="主样品")["items"]
        assert "Al430" not in send(here,"回顾我的要求")[1]
        print("PASS: conflicting edits rejected, superseded source excluded from model history, pause and forget persist")

        inbox=host.api("inbox")
        host.api("set_inbox",policy=dict(inbox["policy"],local=True,history=True),generation=inbox["generation"])
        origin=send(here,"记录一条待办事项")[0]["reply_to"]
        remember(origin,0,"极光光谱标定 机密记号 AC976",True)
        assert "AC976" not in send(here,"下周日程")[1]
        assert "AC976" not in send(other,"今天需要讨论极光光谱标定误差")[1]
        notices=host.api("inbox")["notices"]
        assert any(src["message"]==origin for m in notices for src in m["sources"]), notices
        host.api("allow_inbox",space=here,allow=False)
        assert not any("光谱" in m["title"] for m in peer.api("inbox")["notices"])
        print("PASS: approved local topic match without sending personal note to either model, exclusion removes notice")

        host.api("pause_memory",space=here,pause=True)
        data=backups["export"](host)
        assert b"AC976" not in data
        plan=backups["inspect"](new,data)
        backups["call"](new,plan["id"]+"/restore")
        saved=new.api("memories",space=here)
        assert saved["paused"] and len(saved["items"])==1 and saved["items"][0]["personal"] and not saved["items"][0]["included"]
        assert not new.api("inbox")["policy"]["local"]
        print("PASS: encrypted transfer retains corrections, exclusion and pause without enabling background processing")


if __name__ == "__main__":
    helpers["suite"](run)
