"""Real registered tools on an isolated test network. All data are synthetic."""
from __future__ import annotations

import contextlib
import json
import runpy
import sqlite3
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from test_device import Device, wait

helper = runpy.run_path(str(Path(__file__).with_name("verify-assistant.py")))


def exercise(base, executable, server):
    host, client, worker = (Device(base / n, executable) for n in ("host", "client", "worker"))
    with contextlib.ExitStack() as stack:
        for d in (host, client, worker):
            stack.callback(d.stop)
            d.start()
        host.manage("host", name="主设备", ip="127.0.0.1")
        client.pair(host, "随身平板")
        worker.pair(host, "测试台")
        log = base / "runs.log"
        script = base / "private-probe.py"
        script.write_text(f"""import base64,json,pathlib,time
log = pathlib.Path({str(log)!r})
with log.open('a') as f:
    f.write('called\\n')
print('ms,reading\\n0,165',flush=True)
time.sleep(2.2)
print('1,167\\n2,164')
print('!pa.output:'+json.dumps(['读数.csv',base64.b64encode(b'ms,reading\\n0,165\\n1,167\\n2,164\\n').decode()]))
""", encoding="utf-8")

        def register(needs_input=False):
            return worker.manage("register_program", workspace=worker.workspace, spec=dict(
                path=str(script), title="采集三次", impact="仅写入临时验收记录", seconds=30,
                input=needs_input))["executor"]["tools"][0]

        first = register()
        assert not client.api("targets")
        worker.manage("executor", enabled=True, workspace=worker.workspace)
        target = wait(lambda: client.api("targets"))[0]
        assert target["tools"] == [first]
        assert "private-probe" not in json.dumps(target)
        host.api("configure", input={"service": {"name": "本地测试模型", "api": "chat",
                "endpoint": f"http://127.0.0.1:{server.server_port}", "models": [{"id": "qa"}]}})
        choice = client.api("overview")["defaults"]
        space = client.api("create", kind="project", title="测量")["id"]

        def latest():
            return host.api("thread", id=space)["runs"][-1]

        def proposal(tool):
            reply = helper["ask"](client, space, choice, "请在测试台采集三次", server,
                                  [("propose_device_tool", {"action": "device_1_action_1"})])
            assert reply["phase"] == "complete", reply
            req = json.dumps(server.calls[0], ensure_ascii=False)
            assert "device_1_action_1" in req and "采集三次" in req
            assert "private-probe" not in req and "仅写入临时验收记录" not in req, req
            run = latest()
            ticket = run["ticket"]
            assert ticket["message"] == reply["id"] and run["stage"] == "waiting", run
            assert ticket["proposal"]["tool"] == tool["key"] and not ticket["proposal"]["code"]
            return dict(id=ticket["id"], fingerprint=run["fingerprint"])

        def ended(timeout=25):
            wait(lambda: latest()["stage"] not in ("running", "waiting", "stopping", "approved",
                                                    "claimed", "queued", "received", "granted"), timeout)
            return latest()

        denied = proposal(first)
        client.api("decide", **denied, decision="skip")
        assert latest()["stage"] == "rejected" and not log.exists()
        current = proposal(first)
        with ThreadPoolExecutor(2) as pool:
            list(pool.map(lambda who: who.api("decide", **current, decision="allow"), (client, host)))
        wait(lambda: "165" in latest()["output"])
        host.stop()

        def persisted():
            with contextlib.closing(sqlite3.connect(worker.home / "assistant.sqlite3")) as db:
                return db.execute("SELECT state FROM receipts WHERE id=?", (current["id"],)).fetchone() == ("pending",)

        wait(persisted)
        host.start()
        result = ended()
        assert result["stage"] == "completed" and "2,164" in result["output"], result
        assert result["files"][0]["title"] == "读数.csv", result
        assert log.read_text().splitlines() == ["called"]
        print("PASS two decisions, host offline, real program ran once with file and live output", flush=True)

        readback = helper["ask"](client,space,choice,"查查设备传回的文件，第二行的读数是多少",server,[])
        assert readback["details"]["citations"][0]["id"] == result["files"][0]["id"], readback
        assert "1,167" in helper["replay"](server.calls[0])
        helper["ask"](client, space, choice, "根据历史找回当时的数据", server,
                      [("recall",dict(query="读数.csv",message=0,start=0))])
        assert "读数.csv" in helper["replay"](server.calls[1])
        print("PASS follow-up used returned document, recall linked its originating message",flush=True)

        changed = proposal(first)
        script.write_text("raise SystemExit('changed')", encoding="utf-8")
        client.api("decide", **changed, decision="allow")
        gone = ended()
        assert gone["stage"] in ("unavailable", "failed") and not gone["granted"], gone
        assert log.read_text().splitlines() == ["called"]
        worker.manage("remove_program", key=first["key"], workspace=worker.workspace)
        print("PASS file replaced after proposal was blocked before approval reached the worker", flush=True)
        script.write_text("""from pathlib import Path
print(Path('input.bin').read_bytes().hex())
""", encoding="utf-8")
        second = register(True)
        assert second["key"] != first["key"]

        def advertised(tool):
            return any(t.get("tools") == [tool] for t in client.api("targets"))

        wait(lambda: advertised(second))
        file, = client.api("upload", space=space, files=[helper["upload"]("配置.raw", b"\x00\xfe\x82A")])
        grant = {k: file[k] for k in ("id", "version", "name", "size", "digest")}
        read = proposal(second)
        try:
            client.api("decide", **read, decision="allow")
            raise AssertionError("must choose the actual input first")
        except RuntimeError:
            pass
        client.api("decide", **read, decision="allow", input=grant)
        result = ended()
        assert result["stage"] == "completed" and "00fe8241" in result["output"], result
        print("PASS registration revision is unique and input.bin is the approved file", flush=True)

        worker.manage("remove_program", key=second["key"], workspace=worker.workspace)
        script.write_text(f"""from pathlib import Path
import time
print('ready', flush=True)
time.sleep(6)
Path({str(log)!r}).write_text('wrong')
""", encoding="utf-8")
        third = register()
        worker.stop()
        worker.start()
        wait(lambda: advertised(third))
        running = proposal(third)
        client.api("decide", **running, decision="allow")
        wait(lambda: "ready" in latest()["output"])
        worker.manage("remove_program", key=third["key"], workspace=worker.workspace)
        result = ended()
        assert result["stage"] in ("stopped", "unavailable", "failed"), result
        wait(lambda: not advertised(third))
        time.sleep(6)
        assert log.read_text().splitlines() == ["called"]
        print("PASS restart kept registration, local revocation stopped running program", flush=True)


if __name__ == "__main__":
    helper["suite"](exercise)
