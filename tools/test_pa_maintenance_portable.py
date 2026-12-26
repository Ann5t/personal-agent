"""Same-preview service data, using the platform's actual store creator."""
import contextlib
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import time
import unittest

import pa_maintenance as pa


def service():
    root = Path(__file__).resolve().parents[1]
    target = Path(os.environ.get("CARGO_TARGET_DIR", root / "target"))
    name = "agent-chat-service" + (".exe" if os.name == "nt" else "")
    binary = Path(os.environ.get("PA_TEST_NATIVE_EXECUTOR", target / "debug" / name))
    if not binary.is_file():
        raise unittest.SkipTest("build agent-chat-service first")
    if subprocess.check_output([binary, "--version"], text=True).strip() != pa.VERSION:
        raise RuntimeError("Build the current service before testing maintenance")
    return binary


ORIGINALS = """
    INSERT INTO projects VALUES(7,'合成项目');
    INSERT INTO rooms(id,remote,title,project) VALUES(8,'fixture','合成会话',7);
    INSERT INTO assets(id,project,name,kind) VALUES
      (11,7,'同名原件.txt','text'),(12,7,'同名原件.txt','text');
    INSERT INTO parts(asset,data) VALUES(11,x'41'),(12,x'42');
    INSERT INTO version_history VALUES(7,'同名原件.txt',1,11);
    UPDATE version_groups SET stamp=stamp+1,selected=11,version=1;
    INSERT INTO material_pins VALUES(8,7,x'0102',12);
"""


class Portable(unittest.TestCase):
    def setUp(self):
        self.exe = service()
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.base = self.root / "原工作区"
        self.path = self.base / "data" / pa.DB
        self.snap = self.root / "同版 备份"
        self.target = self.root / "恢复"
        subprocess.run([self.exe, "--check-store", self.path.parent], check=True, capture_output=True)
        self.seed(ORIGINALS)

    def seed(self, sql):
        with contextlib.closing(sqlite3.connect(self.path)) as db:
            db.executescript(sql)

    def seed_live_reference(self):
        self.seed("""
            INSERT INTO rooms(id,remote,title,project) VALUES(9,'walk','步行',7);
            INSERT INTO devices VALUES('phone','android',0,0),('desk','desktop',0,0);
            INSERT INTO turns(seq,room,prompt,reply,state) VALUES
                (1,8,'再核对一下末班车。','','running'),(2,9,'还要走多远？','','running');
            INSERT INTO turn_senders VALUES(1,'phone'),(2,'desk');
            INSERT INTO prior_reads VALUES(2,1);
            UPDATE turns SET prompt=prompt||char(10)||'引导 · 新增的接送地点' WHERE seq=1;
            UPDATE turns SET state='complete',reply='稍后才写的答复';
        """)
        pa.backup(self.base, self.snap)
        pa.restore(self.snap, self.target)

    def test_interrupted_followups_have_their_own_sender_and_reviewable_scope(self):
        self.seed("""
            INSERT INTO devices VALUES('phone','android',0,0),('desk','desktop',0,0);
            INSERT INTO turns(seq,room,prompt,reply,state) VALUES(1,8,'到哪集合？','','running');
            INSERT INTO turn_senders VALUES(1,'phone');
            INSERT INTO accepted_guides SELECT seq,length(prompt)+length(char(10)||'引导 · ')+1,'desk'
                FROM turns WHERE seq=1;
            UPDATE turns SET prompt=prompt||char(10)||'引导 · 集合改到东门' WHERE seq=1;
            UPDATE turns SET state='interrupted' WHERE seq=1;
        """)
        pa.backup(self.base, self.snap)
        pa.restore(self.snap, self.target)
        with pa.database(self.target / "data" / pa.DB) as db:
            self.assertEqual(db.execute("SELECT device FROM accepted_guides").fetchall(), [("",)])
            self.assertEqual(db.execute("""SELECT substr(t.prompt,g.first_char) FROM turns t
                JOIN project_guides g ON t.seq=g.turn""").fetchall(), [("集合改到东门",)])
        self.seed("UPDATE devices SET revoked=1 WHERE id='desk'")
        change = pa.review_restore(self.base, self.target)["changes"]["project_guides"]
        self.assertEqual((change["recovered_ids"], change["current_ids"]), ([1], []))
        pa.backup(self.base, self.root / "withdrawn")
        pa.restore(self.root / "withdrawn", self.root / "withdrawn-copy")
        with pa.database(self.root / "withdrawn-copy" / "data" / pa.DB) as db:
            self.assertEqual(db.execute("SELECT device FROM accepted_guides").fetchall(), [("withdrawn",)])
            self.assertEqual(db.execute("SELECT count(*) FROM project_guides").fetchone(), (0,))

    def test_live_excerpt_hidden_after_source_revocation_with_same_length(self):
        self.seed_live_reference()
        self.seed("UPDATE devices SET revoked=1 WHERE id='phone'")
        for base, visible in ((self.base, 0), (self.target, 1)):
            with pa.database(base / "data" / pa.DB) as db:
                self.assertEqual(db.execute("SELECT * FROM prior_reads").fetchall(), [(2, 1)])
                self.assertEqual(db.execute("SELECT * FROM cited_requests").fetchall(), [(2, 1, 9)])
                self.assertEqual(db.execute("SELECT count(*) FROM visible_prior_reads").fetchone(), (visible,))
        change = pa.review_restore(self.base, self.target)["changes"]["cited_requests"]
        self.assertEqual((change["recovered_ids"], change["current_ids"]), ([2], [2]))

    def test_same_reference_changed_from_live_excerpt_to_longer_or_full_exchange(self):
        self.seed_live_reference()
        same = pa.review_restore(self.base, self.target)
        self.assertFalse(any(v["recovered_only"] or v["current_only"] for v in same["changes"].values()))
        for sql, current in (
            ("UPDATE cited_requests SET chars=(SELECT length(prompt) FROM turns WHERE seq=1)", [2]),
            ("DELETE FROM cited_requests WHERE turn=2 AND source=1", []),
        ):
            self.seed(sql)
            review = pa.review_restore(self.base, self.target)
            delta = {k: (v["recovered_ids"], v["current_ids"]) for k, v in review["changes"].items()
                     if v["recovered_only"] or v["current_only"]}
            self.assertEqual(delta, {"cited_requests": ([2], current)})
            self.assertNotIn("接送地点", json.dumps(review, ensure_ascii=False))
        pa.review_restore(self.base, self.target, review["code"])
        for base, limit in ((self.base, None), (self.target, 9)):
            with pa.database(base / "data" / pa.DB) as db:
                self.assertEqual(db.execute("SELECT turn,source,chars FROM visible_prior_reads").fetchall(),
                                 [(2, 1, limit)])

    def seed_followup(self):
        self.seed("""
            INSERT INTO devices VALUES('synthetic-desk','desktop',0,0);
            INSERT INTO turns(seq,room,prompt,reply,state) VALUES
             (1,8,'准备光学资料','初稿','running'),
             (2,8,'考试延期到后天。','','running'),
             (3,8,'考试改到后天。','','running'),
             (4,8,'我的打印机能用。','','running'),
             (5,8,'我的打印机坏了。顺带解释私人图纸。','旧答沿用旧条件','running');
            INSERT INTO turn_senders SELECT seq,'synthetic-desk' FROM turns;
            UPDATE turns SET state='complete';
            INSERT INTO personal VALUES(1,'打印机','fact','我的打印机能用。',0);
            INSERT INTO personal_sources VALUES(1,4);
            INSERT INTO personal_reads VALUES(5,1);
            UPDATE personal SET retired=1 WHERE id=1;
            INSERT INTO personal VALUES(2,'打印机','fact','我的打印机坏了。',0);
            INSERT INTO personal_sources VALUES(2,5);
            INSERT INTO documents(id,project,source,goal,version,high) VALUES(1,7,1,'光学资料',1,1);
            INSERT INTO document_versions(doc,version,author,detail,pages) VALUES(1,1,1,'首版',1);
            INSERT INTO document_edits VALUES(1,1,1,0,'text','手改正文',1,1);
            INSERT INTO document_tasks(doc,origin,device,project,room,kind,request,needs,cue,deadline,occasion,state)
             VALUES(1,1,'synthetic-desk',7,8,'use','跟进','[]','',2000000000,'改期后','closed'),
                   (1,1,'synthetic-desk',7,8,'wait','等附件','[]','',2000000000,'改期后','open');
            UPDATE document_tasks SET schedule_source=2;
            UPDATE request_files SET exam_task=1 WHERE turn=2;
            UPDATE request_files SET exam_task=0 WHERE turn=3;
        """)

    def test_only_exam_message_binding_changed(self):
        self.seed_followup()
        self.seed("UPDATE document_tasks SET state='closed'")
        pa.backup(self.base, self.snap)
        pa.restore(self.snap, self.target)
        same = pa.review_restore(self.base, self.target)
        self.assertFalse(any(v["recovered_only"] or v["current_only"] for v in same["changes"].values()))
        self.seed("UPDATE request_files SET exam_task=0 WHERE turn=2; "
                  "UPDATE request_files SET exam_task=NULL WHERE turn=3;")
        review = pa.review_restore(self.base, self.target)
        delta = {k: (v["recovered_ids"], v["current_ids"]) for k, v in review["changes"].items()
                 if v["recovered_only"] or v["current_only"]}
        self.assertEqual(delta, {"request_files": ([2, 3], [2])})
        self.assertNotIn("考试延期", json.dumps(review, ensure_ascii=False))

    def test_changed_notice_and_effective_correction_without_any_new_text(self):
        self.seed_followup()
        before = pa.snapshot_digest(self.path)
        pa.backup(self.base, self.snap)
        pa.restore(self.snap, self.target)
        self.assertEqual(pa.snapshot_digest(self.path), before)
        self.seed("UPDATE document_tasks SET schedule_source=3 WHERE kind='use';"
                  "UPDATE request_files SET exam_task=1 WHERE turn=3;"
                  "UPDATE change_steps SET late=1 WHERE turn=5;")
        review = pa.review_restore(self.base, self.target)
        self.assertEqual(review["changes"]["document_tasks"]["recovered_ids"], [1, 2])
        self.assertEqual(review["changes"]["current_corrections"]["recovered_ids"], [5])
        self.assertEqual(review["changes"]["request_files"]["recovered_ids"], [3])
        self.assertNotIn("打印机", json.dumps(review, ensure_ascii=False))
        pa.review_restore(self.base, self.target, review["code"])
        for _ in range(2):
            subprocess.run([self.exe, "--check-store", self.target / "data"], check=True, capture_output=True)
            with pa.database(self.target / "data" / pa.DB) as db:
                self.assertEqual(db.execute("SELECT body,owner FROM document_edits").fetchone(), ("手改正文", 1))
                self.assertEqual(db.execute("SELECT deadline,occasion,state FROM document_tasks").fetchall(),
                                 [(2000000000, "改期后", "closed")] * 2)
                self.assertFalse(db.execute("SELECT 1 FROM runnable_documents").fetchone())
                self.assertEqual(db.execute("SELECT stale FROM history_turns WHERE seq=5").fetchone(), (1,))
                self.assertEqual(db.execute("SELECT schedule_source FROM document_tasks").fetchall(), [(2,), (2,)])
                self.assertEqual(db.execute("SELECT turn,exam_task FROM request_files ORDER BY turn").fetchall(),
                                 [(1, None), (2, 1), (3, 0), (4, None), (5, None)])
                self.assertEqual(db.execute("SELECT seq,quote FROM current_corrections").fetchall(),
                                 [(5, "我的打印机坏了。")])

    def test_live_owner_excludes_maintenance_both_ways(self):
        data = self.path.parent
        with pa.stopped(self.base):
            denied = subprocess.run([self.exe, "--check-store", data], capture_output=True, timeout=10)
            self.assertNotEqual(denied.returncode, 0)
        isolated = {key: str(self.root) for key in ("TEMP", "TMP", "HOME", "CODEX_HOME", "PATH", "USERPROFILE")}
        isolated["PA_MODEL_CLI"] = str(self.root / "no-model")
        if os.name == "nt":
            isolated["SystemRoot"] = os.environ["SystemRoot"]  # Winsock
        with subprocess.Popen([self.exe, "--serve", data], cwd=self.root, env=isolated,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as server:
            try:
                for _ in range(100):
                    if (data / "owner.addr").is_file() or server.poll() is not None:
                        break
                    time.sleep(0.05)
                self.assertIsNone(server.poll())
                self.assertTrue((data / "owner.addr").is_file())
                with self.assertRaises(BlockingIOError):
                    pa.backup(self.base, self.snap)
                self.assertFalse(self.snap.exists())
            finally:
                server.terminate()
                server.wait(timeout=10)
        pa.backup(self.base, self.snap)
        pa.verify(self.snap)

    def test_same_originals_changed_selection_history_and_room_pin(self):
        pa.backup(self.base, self.snap)
        pa.restore(self.snap, self.target)
        unchanged = pa.review_restore(self.base, self.target)
        self.assertFalse(any(v["recovered_only"] or v["current_only"]
                             for v in unchanged["changes"].values()))
        self.seed("""
            INSERT INTO version_history VALUES(7,'同名原件.txt',2,12);
            UPDATE version_groups SET stamp=stamp+1,selected=12,version=2;
            UPDATE material_pins SET asset=11 WHERE room=8;
        """)
        with self.assertRaises(ValueError):
            pa.review_restore(self.base, self.target, unchanged["code"])
        review = pa.review_restore(self.base, self.target)
        delta = {k: (v["recovered_only"], v["current_only"]) for k, v in review["changes"].items()
                 if v["recovered_only"] or v["current_only"]}
        self.assertEqual(delta, {"version_groups": (1, 1), "version_history": (0, 1),
                                 "material_pins": (1, 1)})
        self.assertEqual(review["changes"]["version_members"]["recovered"], 2)
        self.assertEqual(review["changes"]["version_groups"]["recovered_references"], [(7, 11)])
        self.assertEqual(review["changes"]["material_pins"]["current_references"], [(8, 11)])
        self.assertNotIn("同名原件", json.dumps(review, ensure_ascii=False))
        pa.review_restore(self.base, self.target, review["code"])
        for base, expected in ((self.base, (12, 11)), (self.target, (11, 12))):
            with pa.database(base / "data" / pa.DB) as db:
                self.assertEqual(db.execute("SELECT selected,asset FROM version_groups,material_pins")
                                 .fetchone(), expected)
