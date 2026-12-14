"""Execution results are not silently shared. Real device, loopback model."""
from __future__ import annotations

import contextlib
import time
import threading
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import runpy
import uuid

from test_device import Device, wait

fixture = runpy.run_path(str(Path(__file__).with_name("verify-assistant.py")))
replay = fixture["replay"]
file_name = "校验数据.txt"
# The value must come from the execution device, never from the source or prompt.
command = "print('run-ok')\nemit('校验数据.txt', 'RETURN-' + str(217 * 709))"
value = f"RETURN-{217 * 709}"
proposal = ("propose_python", dict(device="device_1", title="整理输入", code=command))


def reject(f):
    try:
        f()
    except RuntimeError:
        return
    raise AssertionError("different approval was accepted")


def exercise(root, exe, server):
    host, phone, computer = (Device(root / n, exe) for n in ("host", "phone", "computer"))
    with contextlib.ExitStack() as stack:
        for d in (host, phone, computer):
            stack.callback(d.stop)
            d.start()
        host.manage("host", name="测试主机", ip="127.0.0.1")
        phone.pair(host, "手机")
        computer.pair(host, "算力节点")
        computer.manage("executor", enabled=True, workspace=computer.workspace)
        wait(lambda: phone.api("targets"))
        for api in ("chat","responses","deepseek"):
            provider = host.api("configure",input=dict(service=dict(
                name=api, api=api, endpoint=f"http://127.0.0.1:{server.server_port}",
                models=[dict(id="qa")]),key="loopback"))
            choice = dict(host.api("overview")["defaults"], service=provider["id"], model="qa", web="off")

            def issue(actions, *, goal=True):
                nonlocal space
                server.calls=[]
                server.actions=actions
                server.answer="已根据回执核对"
                server.gate=None
                space = host.api("create",kind="project",title="记录")["id"]
                sent=phone.api("send",input=dict(space=space,choice=choice,
                    text="请在算力节点上执行，再核对实际返回的内容",allow_service=True,
                    request=str(uuid.uuid4()),**({"goal":dict(calls=6,minutes=5)} if goal else {})))
                run=wait(lambda: thread()["runs"])[0]
                assert run["stage"]=="waiting" and run["ticket"]["message"]==sent["answer"]
                return dict(id=run["ticket"]["id"], fingerprint=run["fingerprint"], decision="allow")

            def thread():
                return host.api("thread",id=space)

            space=None
            for share in (False,True):
                allow=issue([proposal]+([fixture["plan_entry"](file_name)] if share else []))
                reject(lambda:phone.api("decide",**allow,recipient="not-this-service",access="read_files"))
                grant=dict(recipient=provider["id"], access="read_files" if share else None)
                result=phone.api("decide",**allow,**grant)
                assert result.get("access")==grant["access"]
                reject(lambda:host.api("decide",**allow,recipient=provider["id"],access=None if share else "read_files"))
                wait(lambda: not thread()["messages"][-1]["phase"] in ("pending","running"),timeout=45)
                t=thread()
                msg=t["messages"][-1]
                assert msg["phase"]=="complete", (msg,t["runs"])
                run=t["runs"][0]
                assert run["stage"]=="completed" and "run-ok" in run["output"]
                assert run["files"][0]["title"]==file_name
                assert "run-ok" in replay(server.calls[1])
                assert (file_name in replay(server.calls[1]))==share
                assert len(server.calls)==(3 if share else 2)
                assert (value in replay(server.calls[-1]))==share
                assert any(c["id"]==run["files"][0]["id"] for c in msg["details"]["citations"])==share
                assert value in phone.api("content",id=run["files"][0]["id"])["text"]
                print("PASS",api,"agreed to outcome only" if not share else "model read exact newly returned file",flush=True)

            def readout():
                return thread()["runs"][-1].get("readout",{})
            extra=issue([proposal],goal=False)
            reject(lambda:phone.api("decide",**extra,recipient="different",access="explain"))
            approve=dict(**extra,recipient=provider["id"],access="explain")
            with ThreadPoolExecutor(2) as jobs:
                records=list(jobs.map(lambda d:d.api("decide", **approve),[host,phone]))
            assert all(r["readout"]["phase"]=="pending" for r in records)
            wait(lambda:readout().get("phase") not in (None,"pending","running"))
            assert readout()["phase"]=="complete" and readout()["usage"]["reports"]==1, readout()
            assert len(server.calls)==2
            raw=replay(server.calls[1])
            assert not server.calls[1].get("tools")
            assert "run-ok" in raw and value not in raw and file_name not in raw
            assert "算力节点上执行" in raw
            print("PASS",api,"one text-only interpretation after two approvals",flush=True)
            if api!="chat":
                continue
            for action in ("stop","restart","change"):
                next_job=issue([proposal],goal=False)
                grant=dict(**next_job,recipient=provider["id"],access="explain")
                server.gate=threading.Event()
                phone.api("decide",**grant)
                wait(lambda:len(server.calls)==2)
                assert readout()["phase"]=="running"
                if action=="stop":
                    phone.api("decide",id=next_job["id"],fingerprint=next_job["fingerprint"],decision="stop")
                elif action=="restart":
                    host.stop()
                    host.start()
                else:
                    host.api("configure",input=dict(service=provider,key="new-test-key"))
                server.gate.set()
                expected="stopped" if action=="stop" else "interrupted"
                wait(lambda:readout().get("phase")==expected)
                time.sleep(.85)
                assert len(server.calls)==2 and readout()["phase"]==expected
                assert "已根据回执核对" not in readout()["body"]
                assert thread()["runs"][0]["stage"]=="completed"
                print("PASS",api,action,"during interpretation did not discard device result or replay",flush=True)

if __name__=="__main__":
    fixture["suite"](exercise)
