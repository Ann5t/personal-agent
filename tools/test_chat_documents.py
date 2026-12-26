"""Paired clients keep an accepted manuscript across chat cleanup and recovery."""
import base64
from contextlib import closing, contextmanager, ExitStack
import hashlib
import os
from pathlib import Path
import socket
import sqlite3
import subprocess
import sys
import tempfile
import unittest
import uuid

if sys.platform != "linux":
    raise unittest.SkipTest("Linux service maintenance")

import pa_maintenance as pa
from test_device import pair_chat, wait


@unittest.skipUnless(os.getenv("PA_TEST_NATIVE_EXECUTOR"), "set PA_TEST_NATIVE_EXECUTOR to the service binary")
class ChatDocuments(unittest.TestCase):
    def setUp(self):
        self.binary = Path(os.environ["PA_TEST_NATIVE_EXECUTOR"]).resolve(strict=True)
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.base = self.root / "current"
        self.data = self.base / "data"
        self.env = dict(HOME=temp.name, CODEX_HOME=temp.name, PATH=temp.name,
                        TMPDIR=temp.name, LANG="C.UTF-8")
        self.assertEqual(subprocess.check_output(
            [self.binary, "--version"], env=self.env, text=True, timeout=10).strip(), pa.VERSION)
        subprocess.run([self.binary, "--check-store", self.data],
                       env=self.env, cwd=self.root, check=True, timeout=15)
        # Model output is deterministic input. Manual edits, printing, deletion
        # and all subsequent reads go through the real service.
        with closing(sqlite3.connect(self.data / pa.DB)) as db:
            db.executescript("""
                INSERT INTO projects VALUES(1,'光学');
                INSERT INTO rooms(id,remote,title,project,last_seq) VALUES
                    (1,'one','讲义',1,1),(2,'two','校对',1,2),(3,'other','其他对话',0,3);
                INSERT INTO turns(seq,room,prompt,reply,state) VALUES
                    (1,1,'讲义初稿','初稿已完成','complete'),
                    (2,2,'请检查单位','已补单位','complete'),
                    (3,3,'无关问题','答复','complete');
                INSERT INTO documents(id,project,source,goal,version,high) VALUES(1,1,1,'讲义',2,2);
                INSERT INTO document_versions(doc,version,author,detail,pages) VALUES
                    (1,1,1,'初稿',2),(1,2,2,'补单位',2);
                INSERT INTO document_links VALUES(1,1,1,'初稿'),(1,2,2,'加单位');
                INSERT INTO document_edits VALUES
                    (1,1,1,0,'title','光学复习',0,0),
                    (1,2,1,1,'text','前言',0,0),
                    (1,3,1,2,'text','f=12',0,0),
                    (1,3,2,2,'text','f=12 mm',0,0);
            """)

    def rows(self, query):
        with closing(sqlite3.connect(self.data / pa.DB)) as db:
            return db.execute(query).fetchall()

    @contextmanager
    def serving(self):
        with ExitStack() as stack:
            with socket.socket() as port:
                port.bind(("127.0.0.1", 0))
                addr = "127.0.0.1:" + str(port.getsockname()[1])
            proc = stack.enter_context(subprocess.Popen(
                [self.binary, "--listen", self.data, addr], cwd=self.root, env=self.env,
                stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL))
            stack.callback(lambda: proc.poll() is None and proc.terminate())
            wait(lambda: proc.poll() is not None or (self.data / "owner.addr").exists())
            self.assertIsNone(proc.poll())

            def connect(room, project, platform="linux"):
                send, receive = pair_chat(self, stack, self.binary, self.data, addr, self.env)
                send(op="attach", platform=platform, id=room, project=project, foreground=True)
                history = receive("history", "notice")
                self.assertEqual(history.get("active"), room, history)
                self.assertEqual(receive("ready", "notice")["event"], "ready")
                return send, receive, room, history

            yield connect

    def document(self, peer, action="read", *, allowed=True, **args):
        send, receive, room, _ = peer
        key = uuid.uuid4().hex
        send(op="document", room=room, doc=1, action=action, key=key, **args)
        result = receive("document", "notice")
        self.assertEqual(result.get("key"), key, result)
        self.assertIs(result["ok"], allowed, result)
        return result["data"]

    def paper(self, peer):
        send, receive, room, _ = peer
        page = self.document(peer)
        self.assertEqual(page["version"], 3)
        self.assertTrue(page["writable"])
        self.assertTrue(page["follow"]["printed"])
        parts = {part["part"]: part for part in page["parts"]}
        self.assertTrue(parts[2]["kept"])
        self.assertEqual(parts[2]["text"], "我自己修改的前言")
        self.assertEqual(parts[3]["text"], "f=12 mm")
        self.assertEqual(self.document(peer, version=1)["parts"][-1]["text"], "f=12")
        self.assertEqual(self.document(peer, version=2)["parts"][-1]["text"], "f=12 mm")
        sha = page["print"]["sha"]
        send(op="document_save", doc=1, room=room, version=3, sha=sha)
        html = bytearray()
        while True:
            msg = receive("part", "notice", "transferred")
            if msg["event"] == "transferred":
                break
            self.assertEqual(msg["event"], "part", msg)
            html.extend(base64.b64decode(msg["data"], validate=True))
        self.assertEqual(len(html), page["print"]["bytes"])
        self.assertEqual(hashlib.sha256(html).hexdigest(), sha)
        return html

    def publish(self, peer):
        edit = dict(part=2, text="我自己修改的前言", keep=True)
        self.document(peer, "edit", base=2, edits=[edit])
        self.document(peer, "publish", base=3)
        self.document(peer, "printed", base=3)
        return self.paper(peer)

    def change(self, peer, op, target, text):
        send, receive, _, _ = peer
        send(op=op, id=target, project=1, text=text)
        result = receive("notice", "ready")
        self.assertEqual(result["event"], "ready", result)

    def check_entries(self, connect, entries, project, expected):
        for room in entries:
            peer = connect(room, project)
            links = [link for turn in peer[3]["turns"] for link in turn.get("documents", [])]
            self.assertTrue(any(link["doc"] == 1 and link["print"] == 3 for link in links), links)
            self.assertEqual(self.paper(peer), expected)
        other = connect(3, 0)
        self.assertIsNone(self.document(other, allowed=False))

    def recover(self, entries, project, expected):
        snapshot, restored = self.root / "backup", self.root / "restored"
        pa.backup(self.base, snapshot)
        pa.verify(snapshot)
        pa.restore(snapshot, restored)
        review = pa.review_restore(self.base, restored)
        for table, count in (("documents", 1), ("document_versions", 3), ("printed_copies", 1)):
            change = review["changes"][table]
            self.assertEqual(change["recovered"], count, table)
            self.assertEqual((change["current_only"], change["recovered_only"]), (0, 0), table)
        pa.review_restore(self.base, restored, review["code"])
        self.data = restored / "data"
        with self.serving() as connect:
            self.check_entries(connect, entries, project, expected)

    def purge(self, peer):
        room = peer[2]
        for op, text in (("move", "trash"), ("open", ""), ("purge", str(room))):
            self.change(peer, op, room, text)
        self.assertNotIn((room,), self.rows("SELECT id FROM rooms"))
        self.assertNotIn((room,), self.rows("SELECT room FROM turns"))

    def test_purging_a_contributor_keeps_accepted_versions_and_the_same_print(self):
        with self.serving() as connect:
            first, second = connect(1, 1), connect(2, 1, "android")
            paper = self.publish(first)
            self.purge(second)
            self.assertEqual(self.paper(first), paper)
            self.check_entries(connect, [1], 1, paper)
        self.recover([1], 1, paper)

    def test_reusing_one_historical_part_preserves_the_other_edits_and_print(self):
        with self.serving() as connect:
            first, second = connect(1, 1), connect(2, 1, "android")
            paper = self.publish(first)
            self.purge(second)
            past = self.document(first, version=1)
            self.assertTrue(past["can_reuse"])
            self.assertFalse(past["writable"])
            formula = past["parts"][-1]
            current = self.document(first, compare=formula["part"])
            self.assertFalse(current["can_reuse"])
            self.assertEqual(current["compare"]["text"], "f=12 mm")
            self.assertEqual(self.paper(first), paper)
            edit = dict(part=formula["part"], text=formula["text"], keep=current["compare"]["kept"])
            result = self.document(first, "edit", base=current["version"], edits=[edit])
            self.assertEqual(result["version"], 4)
            self.assertEqual(result["parts"][1]["text"], "我自己修改的前言")
            self.assertTrue(result["parts"][1]["kept"])
            self.assertEqual(result["parts"][-1]["text"], "f=12")
            printed = self.document(first, version=3)
            self.assertEqual(printed["parts"][-1]["text"], "f=12 mm")
            self.assertEqual(printed["print"]["sha"], hashlib.sha256(paper).hexdigest())

    def test_another_editor_can_change_the_same_part_while_history_is_open(self):
        with self.serving() as connect:
            first, second = connect(1, 1), connect(2, 1, "android")
            self.publish(first)
            old = self.document(first, version=1)["parts"][-1]
            page = self.document(first, compare=old["part"])
            self.assertEqual(page["version"], 3)
            self.document(second, "edit", base=3, edits=[dict(part=3, text="f=13 mm", keep=True)])
            self.assertIsNone(self.document(first, "edit", allowed=False, base=page["version"],
                                            edits=[dict(part=old["part"], text=old["text"])]))
            refreshed = self.document(first, compare=old["part"])
            self.assertEqual(refreshed["version"], 4)
            self.assertEqual(refreshed["compare"]["text"], "f=13 mm")
            self.assertTrue(refreshed["compare"]["kept"])

    def test_purging_the_creator_then_last_editor_leaves_a_private_manuscript(self):
        with self.serving() as connect:
            first, second = connect(1, 1), connect(2, 1, "android")
            paper = self.publish(first)
            self.purge(first)
            self.check_entries(connect, [2], 1, paper)
            self.purge(second)
            (room,), = self.rows("SELECT room FROM local_context")
            self.assertGreater(room, 3)
            self.assertEqual(self.rows("SELECT prompt FROM turns WHERE room>3"), [("",)])
            self.check_entries(connect, [room], 0, paper)
        self.recover([room], 0, paper)

    def test_purging_project_preserves_only_existing_entries(self):
        with self.serving() as connect:
            first, second = connect(1, 1), connect(2, 1, "android")
            paper = self.publish(first)
            for action in ("trash", "inbox", "trash", "purge"):
                stamp, = self.rows("SELECT revision FROM project_state WHERE project=1")[0]
                self.change(second, "project_change", 1, f"{action}:{stamp}")
            self.assertEqual(self.rows("SELECT id FROM projects"), [])
            self.check_entries(connect, [1, 2], 0, paper)
        self.recover([1, 2], 0, paper)
