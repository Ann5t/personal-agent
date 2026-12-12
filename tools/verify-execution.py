"""Three actual processes: service, paired client and opt-in compute peer.
The model protocol is simulated on loopback. The execution and persistence are real.
"""
from __future__ import annotations

import argparse
from base64 import b64encode
from concurrent.futures import ThreadPoolExecutor
import contextlib
from pathlib import Path
import runpy
import sqlite3
import tempfile
import threading
import uuid

from test_device import Device, wait

parser = argparse.ArgumentParser()
parser.add_argument("executable", type=Path)
parser.add_argument("--api", choices=["chat", "responses", "deepseek"], default="chat")
args = parser.parse_args()


def exercise(base, provider):
    service, client, worker = [Device(base / name, args.executable) for name in ["host", "client", "worker"]]
    with contextlib.ExitStack() as stack:
        for machine in [service, client, worker]:
            stack.callback(machine.stop)
            machine.start()
        service.manage("host", name="主服务", ip="127.0.0.1")
        endpoint = "http://127.0.0.1:%s/v1" % provider.server_port
        service.api("configure", input={"service": {"name": "隔离测试服务", "api": args.api,
                    "endpoint": endpoint, "models": [{"id": "qa"}]}})
        client.pair(service, "手机")
        worker.pair(service, "执行电脑")
        assert client.workspace == worker.workspace
        assert client.api("targets") == []
        status = worker.manage("executor", enabled=True, workspace=worker.workspace)
        assert status["executor"]["ready"]
        target = wait(lambda: client.api("targets"))[0]
        assert target["name"] == "执行电脑"
        print("PASS: two paired peers, only one opted-in executor", flush=True)
        space = client.api("create", kind="project", title="流量")["id"]
        choice = service.api("overview")["defaults"]

        def next_run(text):
            sent = client.api("send", input={"request": str(uuid.uuid4()), "space": space,
                                             "choice": choice, "text": text})

            def find():
                thread = service.api("thread", id=space)
                if thread["messages"][-1]["phase"] == "failed":
                    raise RuntimeError(thread["messages"][-1]["details"]["error"])
                run = next((r for r in thread["runs"] if r["ticket"]["message"] == sent["answer"]), None)
                if not run and thread["messages"][-1]["phase"] == "complete":
                    raise RuntimeError(f"answer completed without an execution proposal for {text!r}")
                return run
            run = wait(find)
            assert run["stage"] == "waiting" and not run["granted"]
            return {"id": run["ticket"]["id"], "fingerprint": run["fingerprint"]}

        def latest():
            return service.api("thread", id=space)["runs"][-1]

        declined = next_run("device mean reject")
        client.api("decide", **declined, decision="skip")
        assert service.api("decide", **declined, decision="allow")["stage"] == "rejected"
        current = next_run("device mean")
        with ThreadPoolExecutor(2) as pool:
            list(pool.map(lambda who: who.api("decide", **current, decision="allow"), [client, service]))
        wait(lambda: "reading" in latest()["output"])
        client.stop()
        wait(lambda: latest()["stage"] == "completed")
        client.start()
        assert client.api("thread", id=space)["runs"][-1]["output"].splitlines()[-1] == "77"
        print("PASS: refusal, simultaneous approval, interim output and client restart", flush=True)
        current = next_run("device mean slow")
        client.api("decide", **current, decision="allow")
        wait(lambda: latest()["stage"] == "running")
        assert client.api("decide", **current, decision="stop")["stage"] == "stopping"
        wait(lambda: latest()["stage"] == "stopped")
        print("PASS: actual interrupted calculation", flush=True)

        current = next_run("device mean while disconnected")
        service.api("decide", **current, decision="allow")
        wait(lambda: "reading" in latest()["output"])
        service.stop()

        def persisted():
            with contextlib.closing(sqlite3.connect(worker.home / "assistant.sqlite3")) as db:
                return db.execute("SELECT state FROM receipts WHERE id=?", (current["id"],)).fetchone() == ("pending",)
        wait(persisted)
        service.start()
        wait(lambda: latest()["stage"] == "completed")
        assert client.api("targets") == [target], "reporting worker missing until next poll"
        assert latest()["output"].splitlines()[-1] == "77"
        with contextlib.closing(sqlite3.connect(worker.home / "assistant.sqlite3")) as db:
            assert db.execute("SELECT count(*) FROM receipts").fetchone()[0] == 3
        print("PASS: loss of hub, retained output, reconnect and no duplicate work", flush=True)
        # The unused third column is much larger than the model excerpt. An
        # exact final row shows that the executor received actual file bytes.
        def upload(data):
            return {"name": "仪器读数.csv", "mime": "text/plain", "shared": True,
                    "data": b64encode(data.encode("utf-8")).decode("ascii")}

        text = "秒,读数,备注\n0,23.70,起始\n" + "".join(
            f"{i},{i*3}," + ("a" * 16122) + "\n" for i in range(1, 65)
        ) + "65,16.25,结束\n"
        assert 1_000_000 < len(text.encode()) < 1048576
        doc = client.api("upload", space=space, files=[upload(text)])[0]
        grant = {k: doc[k] for k in ["id", "version", "name", "size", "digest"]}
        suggestion = next_run("plot readings")
        claimed = client.api("decide", **suggestion, decision="allow", input=grant)
        assert claimed["ticket"]["input"] == grant and claimed["fingerprint"] != suggestion["fingerprint"]
        wait(lambda: latest()["stage"] == "running")
        service.api("revise", id=doc["id"], base=1, file=upload("秒,读数\n1,10\n2,11"))
        service.api("restore", id=doc["id"], base=2, version=1)
        wait(lambda: latest()["stage"] == "completed")
        result = client.api("preview_result", id=suggestion["id"])
        assert not result["may_revise"] and result["saved"] is None
        assert result["table"]["rows"][0] == ["0","23.70","47.4"]
        assert result["table"]["rows"][-1] == ["65","16.25","32.5"]
        params = {"id": suggestion["id"], "fingerprint": claimed["fingerprint"], "revise": False}
        with ThreadPoolExecutor(2) as pool:
            copies = list(pool.map(lambda who: who.api("keep_result", **params), [client,service]))
        saved = client.api("content", id=copies[0]["id"])
        assert copies[0] == copies[1] and saved["table"] == result["table"]
        assert saved["origin"] == [claimed["ticket"]["message"], suggestion["id"]]
        assert service.api("content", id=doc["id"])["document"]["version"] == 3
        assert len(client.api("files",space=space)) == 2
        print("PASS: scoped 1 MB transfer, actual CSV computation, restore in flight, concurrent save", flush=True)
        worker.manage("switch", remote=False)
        assert not worker.manage("status")["executor"]["enabled"]
        wait(lambda: not client.api("targets"))
        print("PASS: no execution permission transfer on workspace change", flush=True)


fixture = runpy.run_path(str(Path(__file__).with_name("test-provider.py")))
provider = fixture["ThreadingHTTPServer"](("127.0.0.1", 0), fixture["Fixture"])
threading.Thread(target=provider.serve_forever, daemon=True).start()
try:
    with tempfile.TemporaryDirectory(prefix="pa-device-run-") as directory:
        exercise(Path(directory), provider)
finally:
    provider.shutdown()
    provider.server_close()
