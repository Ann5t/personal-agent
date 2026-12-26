"""End-to-end Linux service test with two paired protocol clients and a real executor."""
import base64
from contextlib import closing, ExitStack
import hashlib
import os
from pathlib import Path
import shutil
import socket
import sqlite3
import subprocess
import sys
import tempfile
import unittest

from task_trace import logs
from test_device import pair_chat, wait

if sys.platform != "linux":
    raise unittest.SkipTest("Requires a Linux service and sandbox")

import pa_maintenance as pa


@unittest.skipUnless(os.getenv("PA_TEST_NATIVE_EXECUTOR"), "set PA_TEST_NATIVE_EXECUTOR to the service binary")
class RemoteHandoff(unittest.TestCase):
    def setUp(self):
        self.stack = ExitStack()
        self.addCleanup(self.stack.close)
        self.binary = Path(os.environ["PA_TEST_NATIVE_EXECUTOR"]).resolve(strict=True)
        self.root = Path(self.stack.enter_context(tempfile.TemporaryDirectory()))
        self.data = self.root / "data"
        self.worker = self.root / "executor"
        model = self.root / "model"
        model.mkdir()
        cli = model / "codex-app-server"
        shutil.copyfile(Path(__file__).parent / "fixtures/remote_handoff_model.py", cli)
        cli.chmod(0o700)
        self.env = dict(HOME=str(self.root), CODEX_HOME=str(model), PA_MODEL_CLI=str(cli),
                        LANG="C.UTF-8", PATH=str(self.root), TMPDIR=str(self.root))
        self.assertEqual(subprocess.check_output([self.binary, "--version"], env=self.env,
                                                 text=True, timeout=10).strip(), pa.VERSION)
        with socket.socket() as port:
            port.bind(("127.0.0.1", 0))
            self.addr = "127.0.0.1:" + str(port.getsockname()[1])
        server = self.launch("--listen", self.data, self.addr)
        wait(lambda: server.poll() is not None or (self.data / "owner.addr").exists())
        self.assertIsNone(server.poll())

    def launch(self, *args, invite=b""):
        proc = self.stack.enter_context(subprocess.Popen(
            [self.binary, *args], cwd=self.root, env=self.env,
            stdin=subprocess.PIPE, stdout=subprocess.DEVNULL))
        self.stack.callback(lambda: proc.poll() is None and proc.terminate())
        proc.stdin.write(invite)
        proc.stdin.close()
        return proc

    def connect(self, platform, room=0, project=0):
        connection = self.stack.enter_context(ExitStack())
        self.send, self.receive = pair_chat(self, connection, self.binary, self.data, self.addr, self.env)
        self.send(op="attach", platform=platform, id=room, project=project, foreground=True)
        history = self.expect("history")
        self.assertEqual((history["active"], history["project"]), (room, project))
        self.assertTrue(self.expect("ready")["online"])
        return connection, history

    def expect(self, event):
        row = self.receive(event, "notice", "upload_failed")
        self.assertEqual(row["event"], event, row)
        return row

    def inventory(self):
        self.send(op="executors")
        return self.expect("executors")["executors"]

    def selected(self):
        cards = self.inventory()
        if len(cards) == 1 and cards[0]["available"] and not cards[0]["busy"]:
            return cards[0]["selection"]

    def submit(self, room, key, prompt, executor=""):
        self.send(op="send", id=room, key=key, text=prompt, executor=executor)
        receipt = self.expect("accepted")
        self.assertEqual(receipt["key"], key)
        return receipt["destination"]

    def finished(self, room, tag):
        for _ in range(30):
            snapshot = self.expect("history")
            if snapshot["active"] != room:
                continue
            for row in snapshot["turns"]:
                if row.get("trace") == tag and row["state"] == "complete":
                    return row
        self.fail("no matching completed turn")

    def evidence(self, tag):
        return [r for r in logs(self.root, []) if r["tag"] == tag]

    def test_project_handoff_interrupted_then_explicit_new_turn(self):
        desktop, _ = self.connect("linux")
        invite = subprocess.check_output([self.binary, "--invite-executor", self.data, self.addr],
                                         cwd=self.root, env=self.env, timeout=15)
        worker = self.launch("--executor", self.worker, "计算机", invite=invite)
        target = wait(self.selected)
        self.send(op="project", id=-1, text="行程核算")
        project = self.expect("history")["project"]
        self.assertGreater(project, 0)
        self.expect("ready")
        origin = self.submit(0, "source-room", "准备项目资料")
        self.finished(origin, tag_for("source-room"))

        content = b"173\n281\n"
        self.send(op="upload", id=origin, project=project, shared=True, text="里程.csv",
                  sha256=hashlib.sha256(content).hexdigest())
        self.assertEqual(self.expect("upload_offset")["offset"], 0)
        self.send(op="part", id=len(content), text=base64.b64encode(content).decode())
        self.assertEqual(self.expect("upload_offset")["offset"], len(content))
        self.send(op="commit", id=len(content))
        self.expect("transferred")
        self.send(op="open", id=0)
        # A background parser can still be publishing updates for the old room.
        def new_library():
            row = self.expect("library")
            return row if row["room"] == 0 else None

        library = wait(new_library)
        self.assertEqual((library["room"], library["project"]), (0, project))
        source, = [f["id"] for f in library["files"] if f["shared"] and f["name"] == "里程.csv"]
        self.expect("ready")

        key = "first-job"
        tag = tag_for(key)
        room = self.submit(0, key, "首次核算，合计项目中里程.csv，导出合计.csv", target)
        self.assertNotEqual(room, origin)
        desktop.close()
        _, snapshot = self.connect("android", room, project)
        running = snapshot["turns"][-1]
        self.assertEqual((running["trace"], running["state"]), (tag, "running"))
        self.assertEqual(snapshot["generation"], running["seq"])
        wait(lambda: any(r["event"] == "executor_start" for r in self.evidence(tag)))
        self.send(op="progress", id=running["seq"])
        progress = self.expect("progress")
        self.assertEqual((progress["room"], progress["trace"], progress["state"]), (room, tag, "running"))
        worker.terminate()
        worker.wait(timeout=10)
        wait(lambda: (self.root / "model/unconfirmed").exists())
        wait(lambda: any(not card["online"] for card in self.inventory()))
        self.launch("--executor", self.worker)
        self.assertEqual(wait(self.selected), target)
        (self.root / "model/reconnected").touch()
        lost = self.finished(room, tag)
        self.assertEqual(lost["seq"], running["seq"])
        self.assertEqual(lost["reply"], "计算未确认")
        self.assertTrue(lost["unconfirmed"])
        self.assertEqual((lost["calculations"], lost["computed"], lost["exports"]), (1, 0, []))

        self.send(op="calculation", id=lost["seq"])
        card = self.expect("preview")["text"]
        for text in ("计算机", "里程.csv", "已派发，未收到完整结果，未重试"):
            self.assertIn(text, card)

        key = "new-owner-request"
        success = tag_for(key)
        self.assertEqual(self.submit(room, key, "已核对，请重新核算，仍用同一份项目资料。", target), room)
        done = self.finished(room, success)
        self.assertEqual(done["reply"], "已交付合计")
        self.assertNotEqual(done["seq"], lost["seq"])
        self.assertEqual((done["calculations"], done["computed"]), (1, 1))
        delivery, = done["exports"]
        self.assertEqual(delivery["name"], "合计.csv")
        self.send(op="calculation", id=done["seq"])
        self.assertIn("执行成功", self.expect("preview")["text"])
        self.send(op="download", id=delivery["asset"])
        self.assertEqual(base64.b64decode(self.expect("part")["data"]), b"454\n")
        self.expect("transferred")

        # A project switch leaves neither the source nor this room's export in scope.
        self.send(op="project", id=0)
        self.expect("ready")
        for file_id in (source, delivery["asset"]):
            self.send(op="download", id=file_id)
            response = self.receive("part", "transferred", "upload_failed", "notice")
            self.assertEqual(response["event"], "upload_failed")
            self.expect("transferred")

        with closing(sqlite3.connect((self.data / pa.DB).as_uri() + "?mode=ro", uri=True)) as db:
            rows = db.execute("""SELECT c.turn,c.state,c.asset,i.asset,r.device FROM calculations c
                LEFT JOIN calculation_inputs i ON i.run=c.id
                LEFT JOIN run_routes r ON r.run=c.id ORDER BY c.id""").fetchall()
        device = target.split(".")[0]
        self.assertEqual(rows, [(lost["seq"], "unknown", None, source, device),
                                (done["seq"], "complete", delivery["asset"], source, device)])
        for trace in (tag, success):
            events = [r["event"] for r in self.evidence(trace)]
            for event in ("material_read", "dispatched", "executor_start"):
                self.assertEqual(events.count(event), 1, events)
            self.assertEqual(events.count("executor_sent"), int(trace == success))
            # Exercise the same CLI entry point as pa trace, using the actual logs.
            summary = subprocess.check_output(
                [sys.executable, "-B", Path(__file__).with_name("task_trace.py"), self.root, trace],
                cwd=self.root, env=self.env, timeout=10, text=True)
            self.assertIn("回复已完成", summary)
            self.assertIn("派发计算 1 次", summary)
            self.assertNotIn("里程.csv", summary)
            self.assertNotIn("计算机", summary)
            if trace == tag:
                self.assertIn("compute_unconfirmed", events)
                self.assertIn("计算结果未确认", summary)
                self.assertNotIn("计算结果已确认", summary)
            else:
                self.assertIn("computed", events)
                self.assertIn("计算结果已确认", summary)
                self.assertNotIn("计算结果未确认", summary)


def tag_for(key):
    return hashlib.sha256(key.encode()).hexdigest()[:16]


if __name__ == "__main__":
    if not os.getenv("PA_TEST_NATIVE_EXECUTOR"):
        sys.exit("PA_TEST_NATIVE_EXECUTOR must point to the matching Linux service")
    unittest.main()
