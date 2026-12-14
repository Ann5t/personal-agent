"""Round-trip synthetic workspace data via the public loopback routes.

For cross-platform exercises, pass --write-sample on the first machine and
--read-sample on the second. The fixed phrase is for these generated samples
only. Never use a real user's data or passphrase with this tool.
"""

from __future__ import annotations

import argparse
import base64
import concurrent.futures
from contextlib import ExitStack
import json
from pathlib import Path
import tempfile
import urllib.error
import urllib.request

from test_device import Device, opener

parser = argparse.ArgumentParser()
parser.add_argument("executable", type=Path)
parser.add_argument("--runner", type=Path)
parser.add_argument("--read-sample", type=Path)
parser.add_argument("--write-sample", type=Path)
parser.add_argument("--large", action="store_true")
secret = "QA only 测试用换机口令 🐳".encode()


def call(d, path, body=b"", *, auth=True, workspace="", expect=(200,)):
    headers = {"Content-Type": "application/octet-stream", "x-workspace": workspace}
    if auth:
        headers["Authorization"] = "Bearer " + d.token
    req = urllib.request.Request(d.url + "api/backup/" + path, body, headers)
    try:
        with opener.open(req, timeout=150) as response:
            assert response.status in expect
            assert response.headers["Cache-Control"] == "no-store"
            return json.load(response) if body is not None else response.read()
    except urllib.error.HTTPError as error:
        if error.code not in expect:
            raise AssertionError(
                (path.split("/")[-1], error.code, error.read(200).decode())
            ) from None
        return error.code


def inspect(d, data, phrase=secret, expect=(200,)):
    return call(
        d, "inspect", len(phrase).to_bytes(2, "little") + phrase + data, expect=expect
    )


def upload(name, raw):
    return {
        "name": name,
        "mime": "application/octet-stream",
        "shared": True,
        "data": base64.b64encode(raw).decode(),
    }


def populate(d):
    owner = d.api("create", kind="project", title="书目与课表")
    a = owner["id"]
    c = d.api("create", kind="chat", title="考前记事")
    c = d.api(
        "edit", id=c["id"], revision=c["revision"], edit={"op": "move", "parent": a}
    )
    d.api(
        "edit",
        id=c["id"],
        revision=c["revision"],
        edit={"op": "archive", "archived": True},
    )
    item = upload("课表.md", "周六下午听课".encode())
    raw = upload("原始数据.bin", bytes(range(256)))
    pdf = upload("手册.pdf", b"%PDF-1.7 synthetic header only")
    pdf["pages"] = ["第一页", "第二页参考书目"]
    doc = d.api("upload", space=a, files=[item, raw, pdf])[0]
    d.api(
        "revise",
        id=doc["id"],
        base=1,
        file=upload(item["name"], "周六上午听课".encode()),
    )
    d.api("restore", id=doc["id"], version=1, base=2)
    d.api(
        "configure",
        input={
            "service": {
                "name": "只在原设备保存",
                "endpoint": "https://example.invalid/v1",
                "api": "chat",
                "models": [{"id": "nonexistent"}],
            },
            "key": "synthetic-key",
        },
    )
    d.api(
        "save_draft",
        space=a,
        draft={"request": "migration-unsent", "text": "不要转移"},
        uploads=[item],
    )
    return a


def verify(d, expected_local_draft="留在新机"):
    info = d.api("overview")
    assert not info["services"] and not info["attention"] and not info["busy"]
    assert len(info["spaces"]) == 2
    records = {s["title"]: s for s in info["spaces"]}
    owner = records["书目与课表"]
    old = records["考前记事"]
    assert old["parent"] == owner["id"] and old["archived"]
    assert not d.api("draft", space=owner["id"])["text"]
    assert d.api("draft", space=None)["text"] == expected_local_draft
    files = {f["name"]: f for f in d.api("files", space=owner["id"])}
    doc = files["课表.md"]
    assert [r["version"] for r in d.api("versions", id=doc["id"])] == [3, 2, 1]
    assert d.api("content", id=doc["id"])["text"] == "周六下午听课"
    assert d.api("content", id=doc["id"], version=2)["text"] == "周六上午听课"
    assert base64.b64decode(
        d.api("content", id=files["原始数据.bin"]["id"], download=True)["data"]
    ) == bytes(range(256))
    assert d.api("search", query="参考书目")[0]["page"] == 2
    assert not d.manage("current").get("active")


def export(d):
    ticket = call(d, "export", secret, workspace=d.workspace)["id"]
    path = ticket + "/file"
    data = call(d, path, None)
    assert (
        data.startswith(b"PABK") and "听课".encode() not in data and secret not in data
    )
    call(d, path, None, expect=(410,))
    return data


def roundtrip(home):
    with ExitStack() as stack:

        def device(name):
            d = Device(home / name, args.executable, runner=args.runner)
            stack.callback(d.stop)
            return d.start()

        old = device("original")
        new = device("new")
        project = populate(old)
        call(old, "export", secret, auth=False, expect=(401,))
        call(old, "export", secret, workspace="other", expect=(422,))
        data = export(old) if not args.read_sample else args.read_sample.read_bytes()
        if args.write_sample:
            with args.write_sample.open("xb") as handle:
                handle.write(data)
        new.api(
            "save_draft",
            space=None,
            draft={"request": "migration-destination", "text": "留在新机"},
            uploads=[],
        )
        inspect(new, data, phrase=b"invalid example password", expect=(422,))
        inspect(new, data[:-1] + bytes([data[-1] ^ 1]), expect=(422,))
        assert not new.api("overview")["spaces"]
        first = inspect(new, data)
        call(new, first["id"] + "/discard")
        call(new, first["id"] + "/restore", expect=(422,))
        assert not new.api("overview")["spaces"]
        good = inspect(new, data)
        counts = good["summary"]
        expected = {"projects": 1, "chats": 1, "messages": 0, "files": 3, "versions": 5}
        assert all(counts[k] == n for k, n in expected.items()), counts
        with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
            results = list(
                pool.map(
                    lambda _: call(new, good["id"] + "/restore", expect=(200, 422)),
                    range(2),
                )
            )
        assert results.count(counts) == 1 and results.count(422) == 1
        verify(new)
        inspect(new, data, expect=(422,))
        new.stop()
        new.start()
        verify(new)
        print(
            "PASS: encrypted transfer, foreign workspace, wrong phrase, damaged file, cancel, replay, empty-only, restart"
        )
        print(
            "PASS: chat hierarchy, archive, three versions, PDF page index, byte equality, no key or draft transfer"
        )
        linked = device("paired")
        old.manage("host", name="测试主设备", ip="127.0.0.1")
        linked.pair(old, "测试手机")
        call(linked, "export", secret, expect=(422,))
        assert linked.api("overview")["linked"]["id"] == linked.workspace
        call(linked, "export", secret, workspace=linked.workspace, expect=(422,))
        old.manage("set_client_access", permission="devices", enabled=True)
        call(linked, "export", secret, workspace=linked.workspace, expect=(422,))
        old.manage("set_client_access", permission="devices", enabled=False)
        old.manage("set_client_access", permission="backup", enabled=True)
        assert linked.api("overview")["client_access"] == {"devices": False, "backup": True}
        assert export(linked).startswith(b"PABK")
        inspect(linked, data, expect=(422,))
        phone = device("phone")
        grant = old.manage("issue_code")
        assert phone.manage("join", code=grant["code"], name="备份手机")["waiting"]["preapproved"]
        phone.workspace = phone.manage("poll")["active"]["id"]
        assert phone.api("overview")["linked"]["id"] == linked.workspace
        call(phone, "export", secret, expect=(422,))
        call(phone, "export", secret, workspace="other", expect=(422,))
        call(phone, "export", b"short", workspace=phone.workspace, expect=(422,))
        remote = export(phone)
        dest = device("restored-from-phone")
        reviewed = inspect(dest, remote)
        call(dest, reviewed["id"] + "/restore")
        verify(dest, expected_local_draft="")
        inspect(phone, data, expect=(422,))
        old.manage("set_client_access", permission="backup", enabled=False)
        for peer in (linked, phone):
            call(peer, "export", secret, workspace=peer.workspace, expect=(422,))
        old.manage("set_client_access", permission="backup", enabled=True)
        stale = call(phone, "export", secret, workspace=phone.workspace)["id"]
        phone.manage("switch", remote=False)
        phone.workspace = ""
        call(phone, stale + "/file", None, expect=(410,))
        print("PASS: peer encrypted export to a fresh device, no remote restore or stale access")
        empty = device("shared-destination")
        empty.manage("host", name="空设备", ip="127.0.0.1")
        pending = inspect(empty, data)
        another = device("viewer")
        another.pair(empty, "旧的查看设备")
        call(empty, pending["id"] + "/restore", expect=(422,))
        assert not empty.api("overview")["spaces"]
        print(
            "PASS: active remote workspace blocked, approval after another device pairs refused"
        )
        if args.large:
            for i in range(3):
                part = upload(str(i) + ".bin", bytes([i]) * (13 * 1024 * 1024))
                old.api("upload", space=project, files=[part])
            data = export(old)
            assert len(data) > 39 * 1024 * 1024
            big = device("large")
            meta = inspect(big, data)
            call(big, meta["id"] + "/restore")
            assert len(big.api("files", space=project)) == 6
            old.api(
                "upload",
                space=project,
                files=[upload("over.bin", b"\xaa" * (10 * 1024 * 1024))],
            )
            more = export(old)
            assert len(more) > 48 * 1024 * 1024
            largest = device("larger")
            meta = inspect(largest, more)
            call(largest, meta["id"] + "/restore")
            assert len(largest.api("files", space=project)) == 7
            print("PASS: encrypted exports over the old 48 MiB limit restore intact")


if __name__ == "__main__":
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as folder:
        roundtrip(Path(folder))
