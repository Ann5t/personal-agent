"""Verify that a private, unfinished project import can survive process loss."""

import base64
import contextlib
import runpy
import sys
import tempfile
import uuid
from hashlib import sha256
from pathlib import Path
from test_device import Device

suite = runpy.run_path(str(Path(__file__).with_name("verify-large-files.py")))
stage, rejected, download = suite["stage"], suite["rejected"], suite["download"]


def run(home, exe):
    with contextlib.ExitStack() as stack:
        host, a, b = [Device(home / key, exe) for key in ("host", "a", "b")]
        for d in host, a, b:
            stack.callback(d.stop)
            d.start()
        host.manage("host", name="主设备", ip="127.0.0.1")
        a.pair(host, "平板")
        b.pair(host, "平板")
        space, another = [
            host.api("create", kind="project", title=t)["id"]
            for t in ("资料", "其他项目")
        ]
        raw = b"X" * (2**20) + b"last bytes"
        f = dict(name="记录.txt", mime="text/plain", size=len(raw), sha256=sha256(raw).hexdigest())
        g = dict(name="末尾.txt", mime="text/plain", size=3, sha256=sha256(b"end").hexdigest())
        key = uuid.uuid4().hex
        param = dict(space=space, id=key, files=[f, g])
        ticket = dict(space=space, id=key, position=0)
        stage(a, "begin_import", **param)
        stage(a, "begin_import", **param)

        def status(d):
            return stage(d, "pending_import", space=space)

        assert status(b) is None and status(a)["files"] == [f, g]
        rejected(lambda: stage(b, "drop_import", ticket=ticket, skip=False))
        x = stage(a, "start", size=len(raw), ticket=ticket)
        part = x["part"]

        def append(offset):
            stage(
                a,
                "append",
                id=x["id"],
                offset=offset,
                data=base64.b64encode(raw[offset : offset + part]).decode(),
            )

        append(0)
        assert not host.api("files", space=space)
        rejected(lambda: stage(b, "proof", id=x["id"], offset=0))
        assert stage(a, "proof", id=x["id"], offset=0) == [
            sha256(raw[:part]).hexdigest()
        ]
        print("PASS isolated same-name peer, upload receipt, proof ownership")
        a.stop()
        host.stop()
        host.start()
        a.start()
        p = status(a)
        assert p["progress"]["received"] == part and p["progress"]["complete"] == False
        assert stage(a, "start", size=len(raw), ticket=ticket)["id"] == x["id"]
        append(part)
        sent = stage(a, "finish", id=x["id"])
        assert status(a)["progress"]["complete"]
        print(
            "PASS server and client restart, original transfer resumed, sealed without publication"
        )
        item = dict(name=f["name"], mime=f["mime"], data="", shared=True, staged=sent)
        rejected(lambda: a.api("upload", space=another, files=[item], ticket=ticket))
        rejected(
            lambda: a.api(
                "upload",
                space=space,
                files=[dict(item, name="另一份.txt")],
                ticket=ticket,
            )
        )
        assert status(a)["position"] == 0
        doc = a.api("upload", space=space, files=[item], ticket=ticket)[0]
        rejected(lambda: a.api("upload", space=space, files=[item], ticket=ticket))
        assert len(host.api("files", space=space)) == 1
        assert status(a)["files"] == [g] and status(a)["position"] == 1
        stage(a, "drop_import", ticket=dict(ticket, position=1), skip=True)
        assert (
            status(a) is None
            and not stage(a, "pending_import", space=space, id=key)["files"]
        )
        print(
            "PASS atomic commit, wrong target/metadata and stale retry rejected, skipped item not saved"
        )
        download(b, doc["id"], 1, sha256(raw).hexdigest())
        fresh = uuid.uuid4().hex
        stage(a, "begin_import", **dict(param, id=fresh))
        ticket["id"] = fresh
        x = stage(a, "start", size=len(raw), ticket=ticket)
        append(0)
        stage(a, "drop_import", ticket=ticket, skip=False)
        assert status(a) is None
        rejected(lambda: stage(a, "proof", id=x["id"], offset=0))
        print("PASS cancel discards only unfinished selection")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as root:
        run(Path(root), Path(sys.argv[1]))
