"""Retention boundaries for private resumable project imports. Synthetic data only."""
from __future__ import annotations

import base64
from concurrent.futures import ThreadPoolExecutor
from hashlib import sha256
from contextlib import closing
import sqlite3
import sys
import tempfile
import threading
import time
import uuid
from pathlib import Path

from test_device import Device

PART = 1024 * 1024
TTL_MS = 86_400_000
STALE_TEXT = "已结束或进度有变化"


def stage(device, action, **args):
    return device.api("stage", local=False, input=dict(action=action, **args))


def rejected(action, text=STALE_TEXT):
    try:
        action()
    except RuntimeError as error:
        message = str(error)
        assert "422" in message and (text is None or text in message), message
        return
    raise AssertionError("expired import was accepted: " + repr(action))


def age(device, import_id, payload_id, milliseconds):
    touched = int(time.time() * 1000) - milliseconds
    with closing(sqlite3.connect(str(device.home / "assistant.sqlite3"), timeout=10)) as db:
        db.execute("UPDATE imports SET touched=? WHERE id=?", (touched, import_id))
        if payload_id:
            db.execute("UPDATE payloads SET touched=? WHERE id=?", (touched, payload_id))
        db.commit()
    return touched


def stored_times(device, import_id, payload_id):
    with closing(sqlite3.connect(str(device.home / "assistant.sqlite3"), timeout=10)) as db:
        imported = db.execute("SELECT touched FROM imports WHERE id=?", (import_id,)).fetchone()
        payload = db.execute("SELECT touched FROM payloads WHERE id=?", (payload_id,)).fetchone()
    return imported[0], payload[0]


def begin(device, space, label, size):
    ident = uuid.uuid4().hex
    raw = bytes((i % 251 for i in range(size)))
    item = dict(name=label + ".bin", mime="application/octet-stream", size=size, sha256=sha256(raw).hexdigest())
    ticket = dict(space=space, id=ident, position=0)
    stage(device, "begin_import", space=space, id=ident, files=[item])
    return ident, raw, ticket


def append(device, payload_id, offset, raw):
    end = min(len(raw), offset + PART)
    got = stage(
        device,
        "append",
        id=payload_id,
        offset=offset,
        data=base64.b64encode(raw[offset:end]).decode(),
    )
    assert got == end, (got, end)


def run(home, executable):
    device = Device(home / "host", executable).start()
    try:
        device.manage("host", name="续传边界验收", ip="127.0.0.1")

        def project(label):
            return device.api("create", kind="project", title=label)["id"]

        # Past the 24 hour limit, neither discovery nor any id-bearing operation may revive the job.
        space = project("过期拒绝")
        ident, raw, ticket = begin(device, space, "过期测试", 2 * PART + 13)
        started = stage(device, "start", size=len(raw), ticket=ticket)
        payload = started["id"]
        assert started["received"] == 0
        append(device, payload, 0, raw)
        old = age(device, ident, payload, 25 * 60 * 60 * 1000)
        assert stage(device, "pending_import", space=space) is None
        assert stage(device, "pending_import", space=space, id=ident) is None
        rejected(lambda: stage(device, "start", size=len(raw), ticket=ticket))
        rejected(lambda: append(device, payload, PART, raw))
        rejected(lambda: stage(device, "proof", id=payload, offset=0))
        rejected(lambda: stage(device, "read", id=payload, offset=0))
        rejected(lambda: stage(device, "drop_import", ticket=ticket, skip=False))
        assert stored_times(device, ident, payload) == (old, old)
        with closing(sqlite3.connect(str(device.home / "assistant.sqlite3"), timeout=10)) as db:
            assert db.execute("SELECT received FROM payloads WHERE id=?", (payload,)).fetchone()[0] == PART
        assert stage(device, "pending_import", space=space, id=ident) is None
        print("PASS expired pending hidden; start/append/proof/read/drop rejected without refreshing or advancing")

        # Before the deadline, resume is allowed. Merely calling start must not extend the clock.
        space = project("临近到期")
        ident, raw, ticket = begin(device, space, "临期测试", 2 * PART + 13)
        started = stage(device, "start", size=len(raw), ticket=ticket)
        payload = started["id"]
        append(device, payload, 0, raw)
        old = age(device, ident, payload, TTL_MS - 30_000)
        status = stage(device, "pending_import", space=space)
        assert status and status["progress"]["received"] == PART
        resumed = stage(device, "start", size=len(raw), ticket=ticket)
        assert resumed["received"] == PART and resumed["part"] == PART
        assert stored_times(device, ident, payload) == (old, old)
        append(device, payload, PART, raw)
        status = stage(device, "pending_import", space=space)
        assert status and status["progress"]["received"] == 2 * PART
        print("PASS before deadline pending/start allowed, start does not extend, next real part refreshes")

        # A fully received but unsealed job cannot finish after expiry.
        space = project("过期封存")
        ident, raw, ticket = begin(device, space, "封存测试", PART + 5)
        started = stage(device, "start", size=len(raw), ticket=ticket)
        payload = started["id"]
        append(device, payload, 0, raw)
        append(device, payload, PART, raw)
        age(device, ident, payload, 25 * 60 * 60 * 1000)
        rejected(lambda: stage(device, "finish", id=payload))
        with closing(sqlite3.connect(str(device.home / "assistant.sqlite3"), timeout=10)) as db:
            digest, received = db.execute("SELECT digest,received FROM payloads WHERE id=?", (payload,)).fetchone()
        assert digest is None and received == len(raw)
        print("PASS expired finish rejected and remains unsealed")

        # A sealed job whose final save arrives after expiry cannot commit a document.
        space = project("过期保存")
        ident, raw, ticket = begin(device, space, "保存测试", PART + 7)
        started = stage(device, "start", size=len(raw), ticket=ticket)
        payload = started["id"]
        append(device, payload, 0, raw)
        append(device, payload, PART, raw)
        sealed = stage(device, "finish", id=payload)
        assert sealed == {"id": payload, "size": len(raw)}
        assert len(stage(device, "read", id=payload, offset=0)) > 0
        age(device, ident, payload, 25 * 60 * 60 * 1000)
        item = dict(name="保存测试.bin", mime="application/octet-stream", data="", shared=True, staged=sealed)
        rejected(lambda: device.api("upload", space=space, files=[item], ticket=ticket))
        assert not device.api("files", space=space)
        rejected(lambda: stage(device, "read", id=payload, offset=0))
        assert stage(device, "pending_import", space=space, id=ident) is None
        print("PASS expired upload/save and read rejected; no document committed")

        # Full-file identity: even when every already received byte matches, a
        # replacement whose only difference is in the unseen tail cannot seal.
        space = project("整文件身份")
        ident, expected, ticket = begin(device, space, "整文件身份", 2 * PART + 13)
        actual = bytearray(expected)
        actual[-1] ^= 1
        actual = bytes(actual)
        payload = stage(device, "start", size=len(expected), ticket=ticket)["id"]
        append(device, payload, 0, actual)
        append(device, payload, PART, actual)
        append(device, payload, 2 * PART, actual)
        rejected(lambda: stage(device, "finish", id=payload), "选择的文件与上次不同")
        with closing(sqlite3.connect(str(device.home / "assistant.sqlite3"), timeout=10)) as db:
            digest, received = db.execute("SELECT digest,received FROM payloads WHERE id=?", (payload,)).fetchone()
        assert digest is None and received == len(expected) and not device.api("files", space=space)
        print("PASS full-file SHA-256 mismatch with identical received prefix rejected at seal; no document")


        # Cancel and save share one serialized store lock. Race them and require
        # exactly one committed outcome, never half a document or a revived ticket.
        def race(upload, drop):
            barrier = threading.Barrier(2)

            def attempt(name, action):
                barrier.wait(timeout=10)
                try:
                    return name, True, action()
                except RuntimeError as error:
                    assert "422" in str(error), str(error)
                    return name, False, None

            with ThreadPoolExecutor(max_workers=2) as pool:
                futures = [pool.submit(attempt, "upload", upload), pool.submit(attempt, "drop", drop)]
                return {name: (ok, value) for name, ok, value in (future.result() for future in futures)}

        saved_wins = cancel_wins = 0
        for index in range(20):
            space = project("并发取消保存" + str(index))
            ident, raw, ticket = begin(device, space, "并发保存", 4096)
            payload = stage(device, "start", size=len(raw), ticket=ticket)["id"]
            append(device, payload, 0, raw)
            sealed = stage(device, "finish", id=payload)
            item = dict(name="并发保存.bin", mime="application/octet-stream", data="", shared=True, staged=sealed)
            delay = 0 if index < 2 else (index - 1) * 0.05

            def drop_after_delay():
                if delay:
                    time.sleep(delay)
                return stage(device, "drop_import", ticket=ticket, skip=False)

            result = race(
                lambda: device.api("upload", space=space, files=[item], ticket=ticket),
                drop_after_delay,
            )
            upload_ok, docs = result["upload"]
            drop_ok, _ = result["drop"]
            assert upload_ok != drop_ok, result
            files = device.api("files", space=space)
            status = stage(device, "pending_import", space=space, id=ident)
            if upload_ok:
                saved_wins += 1
                assert len(docs) == 1 and len(files) == 1 and files[0]["name"] == "并发保存.bin", files
                assert status and status["position"] == 1 and status["files"] == []
            else:
                cancel_wins += 1
                assert not files and status is None
                rejected(lambda: stage(device, "read", id=payload, offset=0), None)
        assert saved_wins > 0 and cancel_wins > 0, (saved_wins, cancel_wins)
        print("PASS 20 cancel/save races: one winner each (save=" + str(saved_wins) + ", cancel=" + str(cancel_wins) + "); no partial document")

        skipped_saved = skipped_cancel = 0
        for index in range(12):
            space = project("并发跳过保存" + str(index))
            ident = uuid.uuid4().hex
            raw = bytes((i % 251 for i in range(2048)))
            first = dict(name="并发跳过.bin", mime="application/octet-stream", size=len(raw), sha256=sha256(raw).hexdigest())
            second = dict(name="后续.bin", mime="application/octet-stream", size=5, sha256=sha256(b"later").hexdigest())
            ticket = dict(space=space, id=ident, position=0)
            stage(device, "begin_import", space=space, id=ident, files=[first, second])
            payload = stage(device, "start", size=len(raw), ticket=ticket)["id"]
            append(device, payload, 0, raw)
            sealed = stage(device, "finish", id=payload)
            item = dict(name="并发跳过.bin", mime="application/octet-stream", data="", shared=True, staged=sealed)
            delay = 0 if index < 2 else (index - 1) * 0.05

            def skip_after_delay():
                if delay:
                    time.sleep(delay)
                return stage(device, "drop_import", ticket=ticket, skip=True)

            result = race(
                lambda: device.api("upload", space=space, files=[item], ticket=ticket),
                skip_after_delay,
            )
            upload_ok, docs = result["upload"]
            drop_ok, _ = result["drop"]
            assert upload_ok != drop_ok, result
            files = device.api("files", space=space)
            status = stage(device, "pending_import", space=space, id=ident)
            assert status and status["position"] == 1 and [f["name"] for f in status["files"]] == ["后续.bin"], status
            if upload_ok:
                skipped_saved += 1
                assert len(docs) == 1 and len(files) == 1
            else:
                skipped_cancel += 1
                assert not files
                rejected(lambda: stage(device, "read", id=payload, offset=0), None)
        assert skipped_saved > 0 and skipped_cancel > 0, (skipped_saved, skipped_cancel)
        print("PASS 12 skip/save races: one winner each (save=" + str(skipped_saved) + ", skip=" + str(skipped_cancel) + "); cursor advances once")

        duplicate_saved = duplicate_rejected = 0
        for index in range(8):
            space = project("并发重复保存" + str(index))
            ident, raw, ticket = begin(device, space, "重复保存", 1024)
            payload = stage(device, "start", size=len(raw), ticket=ticket)["id"]
            append(device, payload, 0, raw)
            sealed = stage(device, "finish", id=payload)
            item = dict(name="重复保存.bin", mime="application/octet-stream", data="", shared=True, staged=sealed)
            barrier = threading.Barrier(2)

            def attempt_upload():
                barrier.wait(timeout=10)
                try:
                    return True, device.api("upload", space=space, files=[item], ticket=ticket)
                except RuntimeError as error:
                    assert "422" in str(error), str(error)
                    return False, None

            with ThreadPoolExecutor(max_workers=2) as pool:
                results = [future.result() for future in [pool.submit(attempt_upload), pool.submit(attempt_upload)]]
            assert sorted(ok for ok, _ in results) == [False, True], results
            duplicate_saved += 1
            duplicate_rejected += 1
            assert len(device.api("files", space=space)) == 1
        print("PASS 8 simultaneous duplicate saves: one success and one rejection each; exactly one document")
    finally:
        device.stop()


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("usage: verify-transfer-boundaries.py <personal-agent executable>")
    with tempfile.TemporaryDirectory(prefix="pa-transfer-boundary-") as root:
        run(Path(root), Path(sys.argv[1]))
