import sys
import json
from pathlib import Path
import contextlib
import sqlite3
import tempfile
import unittest
import subprocess
from unittest.mock import patch

if sys.platform != "linux":
    raise unittest.SkipTest("Linux service maintenance")

import fcntl
import pa_maintenance as pa


class InstalledCommands(unittest.TestCase):
    def test_pair_arguments_and_optional_document_worker(self):
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp) / "install space"
            exe = Path(temp) / "service"
            exe.write_text("""#!/bin/sh
printf '%s\\n' "$@" "${PA_MINERU_WORKER:-off}" "${PA_MINERU_PYTHON:-off}"
""")
            (Path(temp) / "codex").symlink_to("/bin/false")
            script = Path(__file__).with_name("pa-server.sh")
            env = dict(HOME=temp, PATH=f"{temp}:/usr/bin:/bin", PA_SERVER_HOME=str(home))
            subprocess.run(["sh", script, "install", exe], check=True, env=env, capture_output=True)
            cmd = home / "bin" / "pa"

            def output(*args):
                return subprocess.check_output([cmd, *args], env=env, text=True).splitlines()

            self.assertEqual(output("pair", "--code", "phone.invalid:8123")[:4],
                             ["--pair", str(home / "data"), "--code", "phone.invalid:8123"])
            self.assertEqual(output("start")[-2:], ["off", "off"])
            env["MINERU_TOKEN"] = "synthetic"
            self.assertEqual(output("start")[-2:], [str(home / "bin/mineru_job.py"), "python3"])
            interpreter = home / "mineru/bin/python"
            interpreter.parent.mkdir(parents=True)
            interpreter.symlink_to(sys.executable)
            self.assertEqual(output("start")[-1], str(interpreter))
            env["PA_MINERU_PYTHON"] = "custom"
            self.assertEqual(output("start")[-1], "custom")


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
          CREATE TABLE queued_targets(message,device,label,arch);
          CREATE TABLE automatic_workers(device,ticket);
          INSERT INTO automatic_workers VALUES(42,'sample-grant');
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

    def test_lab_grants_and_dispatch_are_paused_on_portable_copies(self):
        original = self.base / "data" / pa.DB
        with contextlib.closing(sqlite3.connect(original)) as db:
            db.executescript("""
                CREATE TABLE lab_access(project,allowed,revision);
                INSERT INTO lab_access VALUES(0,1,2);
                CREATE TABLE experiments(state,rev,reason);
                INSERT INTO experiments VALUES('running',2,''),('queued',2,''),('target',1,'');
                CREATE TABLE trials(state,artifact);
                INSERT INTO trials VALUES('running',''),('ok','保留已完成产物');
            """)
        self.backup()
        pa.restore(self.snap, self.target)
        for where in (self.snap / pa.DB, self.target / "data" / pa.DB):
            with pa.database(where) as db:
                self.assertEqual(db.execute("select allowed from lab_access").fetchone(), (0,))
                self.assertEqual(db.execute("select state from experiments").fetchall(),
                                 [("paused",), ("paused",), ("target",)])
                self.assertEqual(db.execute("select * from trials").fetchall(),
                                 [("unknown", ""), ("ok", "保留已完成产物")])
        with pa.database(original) as db:
            self.assertEqual(db.execute("select allowed from lab_access").fetchone(), (1,))

    def test_restored_data_require_current_review_and_lose_pending_authority(self):
        with contextlib.closing(sqlite3.connect(self.base / "data" / pa.DB)) as db:
            db.executescript("""
                PRAGMA user_version=4;
                INSERT INTO turns VALUES(2);
                CREATE TABLE public_checks(id, state, token, device);
                INSERT INTO public_checks VALUES(1,'approved','first','a'),(2,'sent','second','b'),
                  (3,'complete','done','c'),(4,'pending','new',null);
                CREATE TABLE automatic_queue(message,tickets);
                INSERT INTO automatic_queue VALUES(3,'["old"]');
                CREATE TABLE method_state(active,previous,policy,revision);
                INSERT INTO method_state VALUES(4,3,'project',1);
                CREATE TABLE old_removed(source,kind,uid);
            """)
        self.backup()
        pa.restore(self.snap, self.target)
        initial = pa.review_restore(self.base, self.target)
        self.assertTrue(initial["current"])
        with contextlib.closing(sqlite3.connect(self.base / "data" / pa.DB)) as db:
            db.executescript("DELETE FROM turns; INSERT INTO old_removed VALUES('source','chat','private');")
        with self.assertRaises(ValueError):
            pa.review_restore(self.base, self.target, initial["code"])
        review = pa.review_restore(self.base, self.target)
        self.assertEqual(review["schema"], 4)
        self.assertEqual(review["changes"]["turns"]["recovered_only"], 1)
        self.assertEqual(review["changes"]["old_removed"]["current_only"], 1)
        self.assertNotIn("private", json.dumps(review))
        with pa.database(self.target / "data" / pa.DB) as db:
            self.assertTrue(pa.pending(db))
            self.assertEqual(db.execute("select state from public_checks order by id").fetchall(),
                [("withdrawn",),("unknown",),("complete",),("withdrawn",)])
            self.assertEqual(db.execute("select tickets from automatic_queue").fetchone()[0], "[]")
            self.assertEqual(db.execute("select policy from method_state").fetchone()[0], "off")
        pa.review_restore(self.base, self.target, review["code"])
        with pa.database(self.target / "data" / pa.DB) as db:
            self.assertFalse(pa.pending(db))
        with self.assertRaises(ValueError):
            pa.review_restore(self.base, self.target, review["code"])

    def test_scope_and_restore(self):
        self.backup()
        self.assertEqual(set(pa.verify(self.snap)), {pa.DB, str(self.session)})
        pa.restore(self.snap, self.target)
        self.assertEqual((self.target / "codex" / self.session).read_text(), "model context")
        with pa.database(self.target / "data" / pa.DB) as db:
            self.assertEqual(db.execute("select * from devices").fetchall(), [])
            self.assertEqual(db.execute("select * from automatic_workers").fetchall(), [])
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

    def test_backup_keeps_confirmed_history_without_uploads_or_device_ids(self):
        with contextlib.closing(sqlite3.connect(self.base / "data" / pa.DB)) as db:
            db.executescript("""
                CREATE TABLE old_packs(id,device,phase);
                CREATE TABLE old_parts(pack,data);
                CREATE TABLE old_bytes(digest,data);
                CREATE TABLE old_data(pack,digest,body);
                INSERT INTO old_packs VALUES(1,'private-old-a','ready'),(2,'private-old-b','review'),
                (3,'private-old-c','read'),(4,'private-old-d','parts');
                INSERT INTO old_parts VALUES(3,'private-old-content'),(4,'private-old-parts');
                INSERT INTO old_bytes VALUES('a','keep bytes'),('b','private-old-bytes');
                INSERT INTO old_data VALUES(1,'a','approved'),(2,'b','private-old-preview'),
                (3,'a','private-old-also');
            """)
        self.backup()
        pa.restore(self.snap, self.target)
        for db_path in (self.snap / pa.DB, self.target / "data" / pa.DB):
            self.assertNotIn(b"private-old", db_path.read_bytes())
            with pa.database(db_path, True) as db:
                self.assertEqual(db.execute("select body from old_data").fetchall(), [("approved",)])
                self.assertEqual(db.execute("select data from old_bytes").fetchall(), [("keep bytes",)])
        with pa.database(self.base / "data" / pa.DB) as db:
            self.assertEqual(db.execute("select count(*) from old_packs").fetchone(), (4,))

    def test_drafts_and_incomplete_uploads_never_leave_the_source(self):
        with contextlib.closing(sqlite3.connect(self.base / "data" / pa.DB)) as db:
            db.executescript("""
                alter table assets add column room;
                alter table assets add column turn;
                alter table assets add column kind;
                alter table parts add column asset;
                create table drafts_owner(asset,device);
                create table uploads(asset,device,digest);
                create table passages(asset,body);
                insert into assets values(1,2,7,'text'),(2,null,null,'text'),
                    (3,2,null,'text'),(4,null,null,'loading'),(5,0,null,'indexing');
                insert into drafts_owner values(1,42),(3,42),(5,42);
                insert into parts values('sent',1),('shared',2),('private-draft',3),
                    ('private-upload',4),('private-unindexed',5);
                insert into uploads values(2,42,'keep-digest'),(4,42,'private-digest');
                insert into passages values(3,'private-index');
            """)
        self.backup()
        pa.restore(self.snap, self.target)
        for file in (self.snap / pa.DB, self.target / "data" / pa.DB):
            with pa.database(file) as db:
                self.assertEqual(db.execute("select id from assets order by id").fetchall(), [(1,), (2,)])
                self.assertEqual(db.execute("select data from parts where asset is not null order by asset").fetchall(),
                                 [("sent",), ("shared",)])
                self.assertEqual(db.execute("select device,digest from uploads").fetchall(), [("", "keep-digest")])
            self.assertNotIn(b"private-", file.read_bytes())
        with pa.database(self.base / "data" / pa.DB) as db:
            self.assertEqual(db.execute("select count(*) from assets").fetchone(), (5,))
            self.assertEqual(db.execute("select count(*) from drafts_owner").fetchone(), (3,))

    def test_accepted_reply_keeps_its_own_files_but_not_drafts_or_device_authority(self):
        original = self.base / "data" / pa.DB
        with contextlib.closing(sqlite3.connect(original)) as db:
            db.executescript("""
                alter table assets add column room;
                alter table assets add column turn;
                alter table assets add column kind;
                alter table parts add column asset;
                create table drafts_owner(asset,device);
                create table uploads(asset,device,digest);
                create table reply_files(asset primary key,message);
                create table waiting(id primary key,room,body);
                create table discovery_receipts(message,device,request);
                insert into waiting values(10,2,'read the attachment'),(11,2,'follow-up');
                insert into discovery_receipts values(10,42,'private-request');
                insert into assets values(1,2,null,'text'),(2,2,null,'original'),
                    (3,2,null,'text'),(4,3,null,'text'),(5,2,null,'loading'),(6,2,null,'text');
                insert into drafts_owner values(1,42),(2,42),(3,42);
                insert into reply_files values(1,10),(2,10),(4,11),(5,10),(6,12);
                insert into parts values('part-a',1),('part-b',2),('private-draft',3),
                    ('private-wrong-room',4),('private-upload',5),('private-orphan',6);
                insert into uploads values(2,42,'keep-digest'),(4,42,'private-digest');
            """)
        self.backup()
        pa.restore(self.snap, self.target)
        for file in (self.snap / pa.DB, self.target / "data" / pa.DB):
            with pa.database(file) as db:
                self.assertEqual(db.execute("select id from assets order by id").fetchall(), [(1,), (2,)])
                self.assertEqual(db.execute("select * from reply_files order by asset").fetchall(), [(1,10), (2,10)])
                self.assertEqual(db.execute("select data from parts where asset is not null order by asset").fetchall(),
                                 [("part-a",), ("part-b",)])
                self.assertEqual(db.execute("select device,digest from uploads").fetchall(), [("", "keep-digest")])
                self.assertEqual(db.execute("select count(*) from waiting").fetchone(), (2,))
                for table in ("discovery_receipts", "drafts_owner", "devices"):
                    self.assertFalse(db.execute(f"select 1 from {table}").fetchall())
            self.assertNotIn(b"private-", file.read_bytes())
        with pa.database(original) as db:
            self.assertEqual(db.execute("select count(*) from assets").fetchone(), (6,))
            self.assertEqual(db.execute("select count(*) from reply_files").fetchone(), (5,))

    def test_restore_also_cleans_legacy_snapshots_and_pauses_each_external_job(self):
        self.backup()
        file = self.snap / pa.DB
        with contextlib.closing(sqlite3.connect(file)) as db:
            db.executescript("""
                alter table assets add column room;
                alter table assets add column turn;
                alter table assets add column kind;
                alter table parts add column asset;
                insert into assets values(1,1,null,'original'),(2,null,null,'processing');
                insert into parts values('legacy-private-draft',1);
                create table follows(project integer primary key,allowed,revision default 1);
                insert into projects values(7),(9);
                insert into follows values(0,1,4),(7,1,3);
                create table exploration(project);
                insert into exploration values(7);
                create table discovery_failures(project);
                insert into discovery_failures values(0);
                create table source_tasks(asset,state);
                insert into source_tasks values(2,'extract'),(3,'review'),(4,'done');
                create table conversions(running,status);
                insert into conversions values(1,'queued'),(0,'done');
            """)
        manifest = self.snap / "manifest.json"
        meta = json.loads(manifest.read_text())
        meta["files"][pa.DB] = pa.digest(file)
        manifest.write_text(json.dumps(meta))
        pa.restore(self.snap, self.target)
        recovered = self.target / "data" / pa.DB
        self.assertNotIn(b"legacy-private-draft", recovered.read_bytes())
        with pa.database(recovered) as db:
            self.assertEqual(db.execute("select * from follows order by project").fetchall(),
                             [(0, 0, 5), (7, 0, 4), (9, 0, 1)])
            for table in ("exploration", "discovery_failures"):
                self.assertEqual(db.execute(f"select * from {table}").fetchall(), [])
            self.assertEqual(db.execute("select state from source_tasks order by asset").fetchall(),
                             [("unreadable",), ("indexed",), ("done",)])
            self.assertEqual(db.execute("select sum(running) from conversions").fetchone(), (0,))
        pa.verify(self.snap)
        self.assertIn(b"legacy-private-draft", file.read_bytes())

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

    def test_rollback_cannot_revive_waiting_tasks(self):
        with contextlib.closing(sqlite3.connect(self.base / "data" / pa.DB)) as db:
            db.executescript("create table waiting(id); insert into waiting values(4)")
        candidate = self.base / "bin-41"
        candidate.mkdir()
        current = self.base / "bin"
        current.mkdir()
        (current / "version").write_text("new")
        binary = candidate / "agent-chat-service"
        binary.write_text("#!/bin/sh\necho store ok\n")
        binary.chmod(0o700)
        pa.backup(self.base, self.home, self.base / "backup-41")
        with self.assertRaisesRegex(ValueError, "auto-run queued tasks"):
            pa.rollback(self.base, self.home, "41")
        self.assertEqual((current / "version").read_text(), "new")
        (candidate / "queue-policy").write_text("explicit-resume-1\n")
        pa.rollback(self.base, self.home, "41")
        self.assertTrue((current / "agent-chat-service").is_file())
        with pa.database(self.base / "data" / pa.DB) as db:
            self.assertEqual(db.execute("select * from waiting").fetchall(), [(4,)])

    def test_trial_checks_full_store_without_changing_live_devices(self):
        candidate = self.base / "trial"
        candidate.mkdir()
        with self.assertRaisesRegex(ValueError, "migration check failed"):
            def fail(command, **kwargs):
                with contextlib.closing(sqlite3.connect(command[-1] / pa.DB)) as db:
                    self.assertEqual(db.execute("select id from devices").fetchall(), [(42,)])
                    db.executescript("delete from devices")
                return subprocess.CompletedProcess(command, 1, stdout=b"")

            with patch("pa_maintenance.subprocess.run", side_effect=fail):
                pa.check_candidate(self.base, self.home, candidate, "19", candidate)
        self.assertFalse((self.base / "backup-19").exists())
        with pa.database(self.base / "data" / pa.DB) as db:
            self.assertEqual(db.execute("select id from devices").fetchall(), [(42,)])

    def test_reject_future_version(self):
        db = sqlite3.connect(self.base / "data" / pa.DB)
        db.execute("pragma user_version=99")
        db.close()
        with self.assertRaises(ValueError):
            self.backup()
