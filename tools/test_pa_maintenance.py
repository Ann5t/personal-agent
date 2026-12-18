import sys
import json
from pathlib import Path
import contextlib
import sqlite3
import tempfile
import unittest

if sys.platform != "linux":
    raise unittest.SkipTest("Linux service maintenance")

import fcntl
import pa_maintenance as pa


class Recovery(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name)
        self.snap = self.base / "snapshot"
        self.target = self.base / "restored"
        data = self.base / "data"
        data.mkdir()
        self.home = self.base / "codex"
        self.session = Path("sessions/2026/12/17/rollout-2026-12-17T00-00-00-" + "a"*36 + ".jsonl")
        source = self.home / self.session
        source.parent.mkdir(parents=True)
        source.write_text("model context")
        source.with_name(source.name.replace("a"*36, "b"*36)).write_text("unrelated")
        (self.home / "auth.json").write_text("excluded")
        (data / "server.key").write_text("excluded")
        db = sqlite3.connect(data / pa.DB)
        self.addCleanup(db.close)
        db.executescript("""
          PRAGMA journal_mode=WAL;
          PRAGMA user_version=3;
          CREATE TABLE rooms(remote TEXT);
          CREATE TABLE devices(id);
          CREATE TABLE seen(device);
          CREATE TABLE projects(id);
          CREATE TABLE turns(seq);
          CREATE TABLE assets(id);
          CREATE TABLE parts(data BLOB);
          INSERT INTO parts VALUES(X'00ff');
          INSERT INTO devices VALUES(42);
        """)
        db.execute("insert into rooms values(?)", ("a"*36,))
        db.commit()

    def backup(self):
        pa.backup(self.base, self.home, self.snap)

    def test_scope_and_restore(self):
        self.backup()
        self.assertEqual(set(pa.verify(self.snap)), {pa.DB, str(self.session)})
        pa.restore(self.snap, self.target)
        self.assertEqual((self.target / "codex" / self.session).read_text(), "model context")
        with pa.database(self.target / "data" / pa.DB) as db:
            self.assertEqual(db.execute("select * from devices").fetchall(), [])
            self.assertEqual(db.execute("select * from parts").fetchone()[0], b"\0\xff")
        with self.assertRaises(ValueError):
            pa.restore(self.snap, self.target)

    def test_push_material_is_local_and_unread_history_survives(self):
        keydir = self.base / "credentials"
        keydir.mkdir()
        (keydir / "harmony-push.json").write_text("test-private-marker")
        (self.base / "data/push-targets.sqlite3").write_text("test-private-device")
        with contextlib.closing(sqlite3.connect(self.base / "data" / pa.DB)) as db:
            db.executescript("""
                CREATE TABLE push_dispatch(seq, ticket);
                INSERT INTO push_dispatch VALUES(17,'test-private-ticket');
                CREATE TABLE attention(seq);
                INSERT INTO attention VALUES(17);
            """)
        self.backup()
        with pa.database(self.base / "data" / pa.DB) as original:
            self.assertEqual(original.execute("SELECT count(*) FROM push_dispatch").fetchone(), (1,))
        self.assertEqual(set(pa.verify(self.snap)), {pa.DB, str(self.session)})
        self.assertFalse(any(b"test-private-" in p.read_bytes() for p in self.snap.rglob("*") if p.is_file()))
        pa.restore(self.snap, self.target)
        with pa.database(self.target / "data" / pa.DB) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM push_dispatch").fetchone(), (0,))
            self.assertEqual(db.execute("SELECT seq FROM attention").fetchone(), (17,))

    def test_no_overwrite_or_partial_restore(self):
        self.backup()
        with self.assertRaises(ValueError):
            self.backup()
        (self.snap / pa.DB).write_bytes(b"corrupted")
        with self.assertRaises(ValueError):
            pa.restore(self.snap, self.target)
        self.assertFalse(self.target.exists())

    def test_missing_context(self):
        (self.home / self.session).unlink()
        with self.assertRaises(ValueError):
            self.backup()
        self.assertFalse(self.snap.exists())

    def test_only_bound_sessions_are_required_and_copied(self):
        with contextlib.closing(sqlite3.connect(self.base / "data" / pa.DB)) as db:
            db.executescript("""
              ALTER TABLE rooms ADD COLUMN id INTEGER;
              UPDATE rooms SET id=1;
              CREATE TABLE bindings(room INTEGER PRIMARY KEY, remote TEXT);
              INSERT INTO bindings SELECT id,remote FROM rooms;
              INSERT INTO rooms VALUES('bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb',2);
              INSERT INTO rooms VALUES('local-import',3);
              INSERT INTO turns VALUES(9);
            """)
        self.backup()
        self.assertEqual(set(pa.verify(self.snap)), {pa.DB, str(self.session)})
        pa.restore(self.snap, self.target)
        with pa.database(self.target / "data" / pa.DB) as db:
            self.assertEqual(db.execute("select count(*) from rooms").fetchone(), (3,))
            self.assertEqual(db.execute("select * from turns").fetchall(), [(9,)])
        (self.home / self.session).unlink()
        with self.assertRaises(ValueError):
            pa.backup(self.base,self.home,self.base / "incomplete")

    def test_running(self):
        with (self.base / "data/chat.lock").open("wb") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            with self.assertRaises(BlockingIOError):
                self.backup()

    def test_reject_traversal(self):
        self.backup()
        m = self.snap / "manifest.json"
        value = json.loads(m.read_text())
        value["files"]["../secret"] = "unknown"
        m.write_text(json.dumps(value))
        with self.assertRaises(ValueError):
            pa.verify(self.snap)

    def test_reject_future_version(self):
        db = sqlite3.connect(self.base / "data" / pa.DB)
        db.execute("pragma user_version=99")
        db.close()
        with self.assertRaises(ValueError):
            self.backup()
