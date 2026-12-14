"""User-reviewed skills and progressive disclosure on two real loopback apps."""
import contextlib
import runpy
from pathlib import Path

from test_device import Device,wait
import uuid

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

        raw="\ufeff---\r\nname: optical-report\r\ndescription: >\r\n  Review a measurement\r\n  table.\r\nallowed-tools: [Write, Shell]\r\n---\r\n"+("光"*17000)+" end-9090"
        parsed=peer.api("parse_skill",text=raw)
        assert parsed["description"]=="Review a measurement table." and not parsed['automatic']
        assert not host.api("skills",space=here)
        parsed.update(space=here,resources={"references/表.md":"光源 SR-234","scripts/test.py":"RUNS-ONLY-AS-TEXT-ff4"})
        saved=peer.api("save_skill",input=parsed)
        assert peer.api("skills",space=here)[0]["name"]=="optical-report"
        assert not host.api("skills",space=other)
        assert "Review a measurement" not in send(here,"试一下")[1]
        step=lambda file="",offset=0: ("read_skill",dict(name=parsed["name"],file=file,offset=offset))
        use="/skill:optical-report "
        info,log=send(here,use+"检查所有测点",[step("references/表.md"),step(offset=16000),step("../../outside"),step("scripts/test.py")])
        assert info["skill"]["revision"]==1 and "Review a measurement" in log and "end-9090" not in log
        assert "SR-234" not in log and "SR-234" in replay(server.calls[1])
        assert "end-9090" in replay(server.calls[2]) and "RUNS-ONLY-AS-TEXT" not in replay(server.calls[3])
        assert [x["success"] for x in info["activity"]]==[True,True,False,True],info["activity"]
        assert not peer.api("thread",id=here)["runs"]
        print("PASS: reviewed manual skill uses only its own declared references, pages, no inferred tool permissions")
        def reject(device,op,**args):
            try:
                device.api(op,**args)
            except RuntimeError:
                return
            raise AssertionError("request succeeded: "+op)
        for space,private in [(other,False),(here,True)]:
            reject(peer,"send",input=dict(space=space, text=use+"看表",request=str(uuid.uuid4()),choice=choice,allow_service=True,message_only=private))
        assert "Review a measurement" not in send(other,"看表")[1]
        reject(host,"save_skill",input=dict(saved,resources={"../x":"denied"}))
        reject(peer,"save_skill",input=dict(saved,space=None))
        reject(peer,"parse_skill",text=raw.replace("optical-report","-INVALID"))
        saved2=peer.api("save_skill",input=dict(saved,automatic=True))
        reject(host,"save_skill",input=dict(saved,body="outdated"))
        info,log=send(here,"不用我指定技能，检查读数",[step()])
        assert "Review a measurement" in log and "光"*200 not in log and "光"*200 in replay(server.calls[1])
        print("PASS: only the name and description are sent for discovery, revoked scope and stale edits rejected")
        owner=host.api("save_skill",input=dict(parsed,space=None,body="GLOBAL-101",automatic=True))
        assert "GLOBAL-101" in send(other,use+"试一下")[1]
        assert "GLOBAL-101" not in send(here,use+"试一下")[1]
        _,done=ask(peer,here,choice,use+"参考附件",server,[step(),step("references/表.md")],pause=True)
        saved3=host.api("save_skill",input=dict(saved2,automatic=False,body="更新"))
        server.gate.set()
        result=wait(done)
        assert result["phase"]!="complete" and len(server.calls)==2,result
        reject(host,"remove_skill",id=saved["id"],revision=saved["revision"])
        peer.api("remove_skill",id=saved["id"],revision=saved3["revision"])
        assert len(host.api("skills",space=here))==1
        print("PASS: project priority over global skill, mid-turn permission change prevents further sends")
        data=backups["export"](host)
        assert b"GLOBAL-101" not in data
        plan=backups["inspect"](new,data)
        assert plan["summary"]["skills"]==1
        backups["call"](new,plan["id"]+"/restore")
        assert new.api("skills")[0]["automatic"] is False
        clone=new.api("skill",id=owner["id"],revision=1)
        assert clone["body"]=="GLOBAL-101" and clone["resources"]==owner["resources"]
        print("PASS: encrypted transfer retains content and switches automatic discovery off")


if __name__ == "__main__":
    helpers["suite"](run)
