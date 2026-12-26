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
