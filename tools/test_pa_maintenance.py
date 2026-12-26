import base64
import hashlib
import sys
import os
import json
from pathlib import Path
import contextlib
import sqlite3
import shutil
import socket
import time
import tempfile
from unittest.mock import patch
import unittest
import subprocess


if sys.platform != "linux":
    raise unittest.SkipTest("Linux service maintenance")


import pa_maintenance as pa


class InstalledCommands(unittest.TestCase):
    def test_interrupted_install_can_retry_without_taking_over_existing_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp) / "试验"
            exe = Path(tmp) / "service"
            exe.write_text("fixture")
            copy = shutil.copyfile
            def interrupt(src, dst):
                if dst.name == "discovery_job.py":
                    raise InterruptedError()
                return copy(src, dst)
            with patch("pa_maintenance.shutil.copyfile", side_effect=interrupt), self.assertRaises(InterruptedError):
                pa.install(base, exe, packaged=False)
            self.assertFalse((base / "bin").exists())
            (base / "data").mkdir(exist_ok=True)
            pa.install(base, exe, packaged=False)
            self.assertTrue((base / "bin/pa").is_file())
            self.assertEqual((base / "bin/agent-chat-service").read_text(), "fixture")
            with self.assertRaises(ValueError):
                pa.install(base, exe, packaged=False)

    def test_pair_arguments_and_optional_document_worker(self):
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp) / "install space"
            exe = Path(temp) / "service"
            exe.write_text(f"""#!/bin/sh
if [ "$1" = --version ]; then echo {pa.VERSION}; exit 0; fi
printf '%s\\n' "$@" "${{PA_MINERU_WORKER:-off}}" "${{PA_MINERU_PYTHON:-off}}"
""")
            exe.chmod(0o700)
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
            old = Path(temp) / "previous"
            old.mkdir()
            (old / "auth.json").write_text("fixture")
            env["PA_CODEX_HOME"] = str(old)
            for verb in ("login", "start", "enable"):
                bad = subprocess.run([cmd, verb], env=env, capture_output=True, text=True)
                self.assertNotEqual(bad.returncode, 0)
                self.assertIn("模型目录", bad.stderr)
            self.assertEqual(list(old.iterdir()), [old / "auth.json"])
            env["PA_CODEX_HOME"] = str(Path(temp) / "new")
            self.assertEqual(output("start")[-1], "custom")
            self.assertEqual(output("start")[-1], "custom")
            other = Path(temp) / "other"
            subprocess.run(["sh", script, "install", exe], check=True, capture_output=True,
                           env=dict(env, PA_SERVER_HOME=str(other)))
            with self.assertRaises(ValueError):
                pa.model_home(other, Path(env["PA_CODEX_HOME"]))


class Recovery(unittest.TestCase):
    """Use the shipping database creator, never a hand-written earlier schema."""

    @classmethod
    def setUpClass(cls):
        root = Path(__file__).resolve().parents[1]
        target = Path(os.environ.get("CARGO_TARGET_DIR", root / "target"))
        cls.binary = Path(os.environ.get("PA_TEST_NATIVE_EXECUTOR", target / "debug/agent-chat-service"))
        if not cls.binary.is_file():
            subprocess.run(["cargo", "build", "--locked", "-p", "agent-chat-service"], cwd=root, check=True)
        if subprocess.check_output([cls.binary, "--version"], text=True).strip() != pa.VERSION:
            raise RuntimeError("Build the current service before testing maintenance")

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.base = self.root / "current"
        self.path = self.base / "data" / pa.DB
        self.snap = self.root / "snapshot"
        self.target = self.root / "restored"
        self.start(self.base)
        self.seed("""
            INSERT INTO projects VALUES(1,'光学');
            INSERT INTO rooms(id,remote,title,project) VALUES(1,'ephemeral','验收',1);
            INSERT INTO turns(seq,room,prompt,reply,state) VALUES(1,1,'继续','记录','complete');
            INSERT INTO bindings VALUES(1,'ephemeral');
            INSERT INTO devices VALUES('private-phone','phone',0,0);
        """)

    def start(self, base, works=True):
        result = subprocess.run([self.binary, "--check-store", base / "data"], capture_output=True, timeout=10)
        self.assertEqual(result.returncode == 0, works, result.stderr)
        return result

    def seed(self, sql):
        with contextlib.closing(sqlite3.connect(self.path)) as db:
            db.executescript(sql)

    def backup(self):
        pa.backup(self.base, self.snap)
        pa.verify(self.snap)

    def assert_cleared(self, db, *tables):
        for name in tables:
            self.assertIsNone(db.execute(f"select 1 from {name} limit 1").fetchone(), name)

    def test_installed_foreground_status_needs_no_user_manager_does_not_issue_invites_or_restart(self):
        home = self.root / "foreground install"
        pa.install(home, self.binary, packaged=False)
        command = home / "bin/pa"
        data = home / "data"
        for name in ("codex", "systemctl"):
            (self.root / name).symlink_to("/bin/false")
        env = dict(HOME=str(self.root), PATH=f"{self.root}:/usr/bin:/bin",
                   PA_SERVER_HOME=str(home), PA_LISTEN="127.0.0.1:0", LANG="C.UTF-8")

        def status(ok):
            result = subprocess.run([command, "status"], env=dict(env, PA_LISTEN="127.0.0.1:1"),
                                    capture_output=True, text=True, timeout=12)
            self.assertEqual(result.returncode == 0, ok, result)
            return result.stdout + result.stderr

        self.assertIn("pa start", status(False))
        self.assertFalse((data / pa.DB).exists())
        with contextlib.ExitStack() as stack:
            child = stack.enter_context(subprocess.Popen([command, "start"], env=env,
                                        cwd=self.root, stdout=subprocess.DEVNULL))
            stack.callback(lambda: child.poll() is None and child.terminate())
            until = time.monotonic() + 20
            while not (data / "owner.addr").exists():
                self.assertIsNone(child.poll())
                self.assertLess(time.monotonic(), until)
                time.sleep(.04)
            _, version, secret = (data / "owner.addr").read_text().split()
            for _ in range(2):
                output = status(True)
                self.assertIn(version, output)
                self.assertIn("仅本机", output)
                self.assertIn("pa invite-file", output)
                self.assertRegex(output, r"127\.0\.0\.1:\d{2,5}。")
                self.assertNotIn(secret, output)
                self.assertNotIn("systemctl", output)
                self.assertFalse(list(data.glob("*invite-*")))
        self.assertIn("pa start", status(False))

    def test_failed_listener_never_announces_a_ready_service(self):
        with socket.socket() as occupied:
            occupied.bind(("127.0.0.1", 0))
            occupied.listen()
            address = "127.0.0.1:" + str(occupied.getsockname()[1])
            data = self.base / "data"
            self.assertFalse((data / "owner.addr").exists())
            command = [self.binary, "--listen", data, address]
            env = dict(HOME=str(self.root), CODEX_HOME=str(self.root), PATH=str(self.root))
            self.assertFalse((data / "server.der").exists())
            failed = subprocess.run(command, cwd=self.root, env=env, capture_output=True, timeout=10)
            self.assertNotEqual(failed.returncode, 0)
            # Listeners are acquired as a group before the first certificate is issued.
            self.assertFalse((data / "server.der").exists())
            self.assertFalse((data / "owner.addr").exists())

        # The same command must recover once the conflicting process lets go.
        with contextlib.ExitStack() as stack:
            child = stack.enter_context(subprocess.Popen(command, cwd=self.root, env=env,
                                                        stdout=subprocess.DEVNULL))
            stack.callback(child.terminate)
            until = time.monotonic() + 12
            while not (data / "owner.addr").exists():
                self.assertIsNone(child.poll())
                self.assertLess(time.monotonic(), until)
                time.sleep(.04)
            self.assertTrue((data / "server.der").is_file())
            status = subprocess.run([self.binary, "--status", data], cwd=self.root, env=env,
                                    timeout=10, check=True, text=True, capture_output=True)
            self.assertIn(address, status.stdout)

    def test_backup_is_inert_and_only_the_reviewed_directory_can_install(self):
        self.backup()
        before = {p: pa.digest(p) for p in self.snap.iterdir()}
        for mode in ("--check-store", "--stdio", "--invite"):
            result = subprocess.run([self.binary, mode, self.snap, "127.0.0.1:65000"],
                                    capture_output=True, timeout=10)
            self.assertNotEqual(result.returncode, 0)
        self.assertEqual({p: pa.digest(p) for p in self.snap.iterdir()}, before)
        pa.verify(self.snap)
        loose = self.root / "loose"
        (loose / "data").mkdir(parents=True)
        shutil.copyfile(self.snap / pa.DB, loose / "data" / pa.DB)
        self.start(loose, False)
        (loose / "data" / pa.LOCK).touch()
        self.start(loose, False)
        with self.assertRaises(ValueError):
            pa.review_restore(self.base, loose)
        copied = self.root / "copied"
        shutil.copytree(self.base, copied)
        with self.assertRaises(ValueError):
            pa.check_home(copied)
        pa.restore(self.snap, self.target)
        pa.review_restore(self.base, self.target, pa.review_restore(self.base, self.target)["code"])
        pa.check_home(self.target)
        other = self.root / "not reviewed"
        shutil.copytree(self.target, other)
        with self.assertRaises(ValueError):
            pa.check_home(other)
        with contextlib.closing(sqlite3.connect(self.target / "data" / pa.DB)) as db:
            db.executescript("UPDATE projects SET name='changed'")
        with self.assertRaises(ValueError):
            pa.check_home(self.target)

    def test_old_project_numbers_are_not_grants(self):
        with patch.dict(os.environ, PA_DISCOVERY_PROJECT="1", PA_DISCOVERY_PROJECTS="1,2"):
            self.start(self.base)
            with pa.database(self.path) as db:
                self.assertIsNone(db.execute("select 1 from follows where allowed").fetchone())
            self.seed("insert into follows(project,allowed) values(1,1)")
            self.start(self.base)
            with pa.database(self.path) as db:
                self.assertEqual(db.execute("select allowed from follows where project=1").fetchone(), (1,))
            self.seed("update follows set allowed=0 where project=1")
            self.start(self.base)
            with pa.database(self.path) as db:
                self.assertEqual(db.execute("select allowed from follows where project=1").fetchone(), (0,))

    def test_restored_data_require_current_review_and_lose_pending_authority(self):
        self.seed("""
            INSERT INTO follows(project,allowed) VALUES(1,1);
            INSERT INTO lab_access VALUES(1,1,7);
            INSERT INTO experiments(project,turn,key,plan,origin,background,state)
                VALUES(1,1,'key','{}','chat',0,'running');
            INSERT INTO trials(experiment,step,state) VALUES(1,1,'running');
            INSERT INTO work_items(room,project,source,watching,watcher) VALUES(1,1,1,1,'private-phone');
            INSERT INTO work_steps(item,device,scope,source_revision,mode,state)
                VALUES(1,'private-phone','test',1,'spare','queued');
            INSERT INTO quota_policy VALUES('user',50,1);
            INSERT INTO method_state(family,active,policy) VALUES(1,1,'trial');
            INSERT INTO public_checks(project,room,turn,origin,scope,provider,term,address,reason,token,state)
                VALUES(1,1,1,'chat',1,'wiki','q','','why','secret1','sent'),
                      (1,1,1,'chat',1,'wiki','r','','why','secret2','pending');
        """)
        self.backup()
        pa.restore(self.snap, self.target)
        with pa.database(self.target / "data" / pa.DB) as db:
            schema = db.execute("pragma schema_version").fetchone()
            self.assertTrue(pa.pending(db))
        self.assertIn(b"review-restore", self.start(self.target, False).stderr)
        with self.assertRaises(ValueError):
            pa.check_home(self.target)
        before = pa.review_restore(self.base, self.target)
        self.seed("INSERT INTO projects VALUES(2,'私密项目')")
        with self.assertRaises(ValueError):
            pa.review_restore(self.base, self.target, before["code"])
        review = pa.review_restore(self.base, self.target)
        self.assertEqual(review["changes"]["projects"]["current_only"], 1)
        self.assertNotIn("私密项目", str(review))
        pa.review_restore(self.base, self.target, review["code"])
        pa.check_home(self.target)
        self.start(self.target)
        with pa.database(self.target / "data" / pa.DB) as db:
            self.assertEqual(db.execute("pragma schema_version").fetchone(), schema)
            self.assertFalse(pa.pending(db))
            self.assert_cleared(db, "devices", "bindings", "quota_policy", "quota_workers")
            self.assertEqual(db.execute("select busy,book from quota_runtime").fetchall(), [(1, "{}")])
            self.assertEqual(db.execute("select allowed from lab_access").fetchone(), (0,))
            self.assertEqual(db.execute("select sum(allowed) from follows").fetchone(), (0,))
            self.assertEqual(db.execute("select state from experiments").fetchone(), ("paused",))
            self.assertEqual(db.execute("select state from trials").fetchone(), ("unknown",))
            self.assertEqual(db.execute("select watching,watcher from work_items").fetchone(), (0, ""))
            self.assertEqual(db.execute("select state,device from work_steps").fetchone(), ("interrupted",""))
            self.assertEqual(db.execute("select active,policy from method_state").fetchone(), (0, "off"))
            self.assertEqual(db.execute("select state from public_checks order by id").fetchall(),
                             [("unknown",), ("withdrawn",)])
            self.assertEqual(db.execute("select prompt from turns").fetchone(), ("继续",))
        with pa.database(self.path) as db:
            self.assertEqual(db.execute("select state from experiments").fetchone(), ("running",))
            self.assertEqual(db.execute("select id from devices").fetchone(), ("private-phone",))

    def test_restore_keeps_the_print_but_closes_follow_ups_even_after_pairing_again(self):
        self.seed("""
            UPDATE exploration_recall SET enabled=1;
            INSERT INTO turn_senders VALUES(1,'private-phone');
            INSERT INTO documents(id,project,source,goal,version,high) VALUES(1,1,1,'考场资料',1,1);
            INSERT INTO document_versions(doc,version,author,detail,pages) VALUES(1,1,1,'第一次打印',1);
            INSERT INTO document_edits VALUES(1,1,1,0,'text','旧版核对引文',1,0);
            INSERT INTO document_prints(doc,version,sha,pages,bytes) VALUES(1,1,'proof',1,123);
            INSERT INTO rooms(id,remote,title,project) VALUES(2,'second','核对',1);
            INSERT INTO turns(seq,room,prompt,reply,state) VALUES(2,2,'读一下稿子','第一版','complete');
            INSERT INTO prior_reads VALUES(2,1);
            INSERT INTO document_citations VALUES(2,1,1);
            INSERT INTO document_tasks(doc,origin,device,project,room,kind,request,needs,cue,occasion,state)
               VALUES(1,1,'private-phone',1,1,'use','跟到周五','[]','','周五','running'),
                     (1,1,'private-phone',1,1,'wait','等文件','["讲义"]','','','open');
            INSERT INTO document_runs(task,inputs,fingerprint,base,state)
               VALUES(1,'[]','maybe-issued',1,'sent'),(2,'[]','not-issued',1,'preparing');
            INSERT INTO build_steps(note,part,tool,word,step,spec,mode,device)
               VALUES(1,'支架','3D打印机','打印','打印支架','{}','active','private-phone');
        """)
        self.backup()
        self.seed("""UPDATE document_edits SET body='新版核对引文' WHERE part=1;
                     DELETE FROM document_citations WHERE turn=2;
                     DELETE FROM prior_reads WHERE turn=2;""")
        pa.restore(self.snap, self.target)
        review = pa.review_restore(self.base, self.target)
        self.assertNotIn('核对引文', str(review))
        pa.review_restore(self.base, self.target, review["code"])
        self.start(self.target)
        with pa.database(self.target / "data" / pa.DB) as db:
            self.assertEqual(db.execute("select enabled from exploration_recall").fetchone(), (0,))
            self.assertEqual(db.execute("select state,device from document_tasks order by id").fetchall(),
                             [("closed", ""), ("closed", "")])
            self.assertEqual(db.execute("select state from document_runs").fetchall(), [("interrupted",)])
            self.assertEqual(db.execute("select mode,device from build_steps").fetchall(), [("paused", "")])
            self.assertEqual(db.execute("select sha from document_prints").fetchone(), ("proof",))
        with contextlib.closing(sqlite3.connect(self.target / "data" / pa.DB)) as db:
            db.execute("INSERT INTO devices VALUES('private-phone','phone',0,0)")
            self.assert_cleared(db, "runnable_documents")
        self.assertEqual(review["changes"]["document_edits"]["recovered_only"], 1)
        self.assertEqual(review["changes"]["document_citations"]["recovered_ids"], [2])
        self.assertEqual(review["changes"]["prior_reads"]["recovered_ids"], [2])
        with pa.database(self.path) as db:
            self.assertEqual(db.execute("select enabled from exploration_recall").fetchone(), (1,))
            self.assertEqual(db.execute("select state from document_tasks order by id").fetchall(),
                             [("running",), ("open",)])

    def test_accepted_reply_keeps_its_own_files_but_not_drafts_or_device_authority(self):
        self.seed("""
            INSERT INTO assets(id,project,room,turn,name,kind) VALUES
              (1,1,NULL,NULL,'shared','text'),(2,1,1,NULL,'draft','text'),
              (3,1,1,1,'sent','text'),(4,1,NULL,NULL,'partial','loading'),
              (5,1,1,NULL,'pending','text');
            INSERT INTO parts(asset,data) SELECT id,cast(name AS blob) FROM assets;
            INSERT INTO uploads SELECT id,'private-phone','digest-'||id FROM assets;
            INSERT INTO drafts_owner SELECT id,'private-phone' FROM assets WHERE room=1;
            INSERT INTO waiting(id,room,body) VALUES(1,1,'等我确认'),(2,1,'指定设备');
            INSERT INTO reply_files VALUES(5,1),(2,999);
            INSERT INTO discovery_receipts(device,request,signature,room,project,message)
                VALUES('private-phone','request','proof',1,1,1);
            INSERT INTO automatic_queue VALUES(1,'["token"]');
            INSERT INTO queued_targets VALUES(2,'peer','test','cpu','grant');
            INSERT INTO attention(room,seq,kind,destination) VALUES(1,1,'result','private-phone');
            INSERT INTO push_dispatch(seq,device,ticket,status) VALUES(1,'private-phone','ticket','waiting');
        """)
        self.backup()
        with pa.database(self.snap / pa.DB, True) as db:
            self.assertEqual(db.execute("select asset from parts order by asset").fetchall(), [(1,), (3,), (5,)])
            self.assertEqual(db.execute("select * from reply_files").fetchall(), [(5,1)])
            self.assertEqual(db.execute("select distinct device from uploads").fetchall(), [("",)])
            self.assertEqual(db.execute("select destination,delivered is not null from attention").fetchone(), (None,1))
            self.assert_cleared(db, "drafts_owner", "discovery_receipts", "push_dispatch", "devices")
        self.assertNotIn(b"private-phone", (self.snap / pa.DB).read_bytes())
        pa.restore(self.snap, self.target)
        for path in (self.snap / pa.DB, self.target / "data" / pa.DB):
            with pa.database(path, True) as db:
                self.assertEqual(db.execute("select id from waiting order by id").fetchall(), [(1,), (2,)])
                self.assertEqual(db.execute("select message,tickets from automatic_queue").fetchall(), [(1,"[]")])
                self.assertEqual(db.execute(
                    "select message,device,label,arch from queued_targets").fetchall(), [(2,"peer","test","cpu")])
                self.assertRegex(db.execute("select stamp from queued_targets").fetchone()[0],
                                 "^restored-[A-F0-9]{32}$")
        with pa.database(self.path) as db:
            self.assertEqual(db.execute("select count(*) from assets").fetchone(), (5,))

    @contextlib.contextmanager
    def running(self, data):
        isolated = dict(HOME=str(self.root), CODEX_HOME=str(self.root), PATH=str(self.root),
                        TMPDIR=str(self.root), LANG="C.UTF-8")
        with contextlib.ExitStack() as stack:
            server = stack.enter_context(subprocess.Popen(
                [self.binary, "--serve", data], cwd=self.root, env=isolated, stdout=subprocess.DEVNULL))
            stack.callback(lambda: server.poll() is None and server.terminate())
            until = time.monotonic() + 15
            while not (data / "owner.addr").exists():
                self.assertIsNone(server.poll())
                self.assertLess(time.monotonic(), until)
                time.sleep(.04)
            port, version, secret = (data / "owner.addr").read_text().split()
            self.assertEqual(version, pa.VERSION)

            def connect(device):
                conn = stack.enter_context(socket.create_connection(("127.0.0.1", int(port)), timeout=10))
                conn.sendall(secret.encode())
                self.assertEqual(conn.recv(1), b"\1")
                stream = stack.enter_context(conn.makefile("rb"))

                def command(op, *events, **fields):
                    msg = {"op": op, "id": 1, "project": 1, **fields}
                    conn.sendall(json.dumps(msg).encode() + b"\n")
                    for line in stream:
                        row = json.loads(line)
                        if row["event"] in events:
                            return row
                        self.assertNotIn(row["event"], ("error", "fatal", "queue_error", "notice",
                                                       "upload_failed"), row)
                    self.fail(f"No reply to {op}")

                command("attach", "ready", device=device, foreground=True)
                return command

            yield connect

    def test_late_part_after_purge_never_reaches_storage_or_copies(self):
        self.seed("""
            UPDATE rooms SET last_seq=1 WHERE id=1;
            INSERT INTO rooms(id,remote,title,project,last_seq) VALUES(2,'other','保留',1,2);
            INSERT INTO turns(seq,room,prompt,reply,state) VALUES(2,2,'问题','答案','complete');
            INSERT INTO material_ids VALUES(1);
            INSERT INTO assets(id,project,room,turn,name,kind) VALUES(1,1,2,2,'已发','text');
            INSERT INTO parts(asset,data) VALUES(1,x'4142');
        """)
        late = b"late-data-after-permanent-delete-00001"
        self.assertEqual(len(late), 38)
        with self.running(self.base / "data") as connect:
            a, b = connect("alpha"), connect("beta")
            upload = dict(text="附件.txt", shared=False, sha256=hashlib.sha256(b"a" + late).hexdigest())
            self.assertEqual(a("upload", "upload_offset", **upload)["offset"], 0)
            self.assertEqual(a("part", "upload_offset", text="YQ==", id=1)["offset"], 1)
            control = connect("gamma")
            control("open", "ready", id=2)
            self.assertEqual(control("upload", "upload_offset", id=2, **upload)["offset"], 0)
            b("move", "ready", text="trash")
            b("open", "ready")
            self.assertTrue(b("purge", "reorganized", text="1")["removed"])
            response = a("part", "notice", "upload_offset", id=1 + len(late),
                         text=base64.b64encode(late).decode())
            # The same file being uploaded elsewhere is still resumable locally.
            self.assertEqual(control("part", "upload_offset", text="YQ==", id=1)["offset"], 1)
        self.backup()
        pa.restore(self.snap, self.target)
        for path in (self.path, self.snap / pa.DB, self.target / "data" / pa.DB):
            with self.subTest(copy=path.parent), pa.database(path, path.parent == self.snap) as db:
                expected = [(2, "text", b"AB")]
                if path == self.path:
                    expected.append((2, "loading", b"a"))
                self.assertEqual(db.execute("""select a.room,a.kind,p.data from parts p
                                 left join assets a on a.id=p.asset order by p.idx""").fetchall(), expected)
                self.assertIsNone(db.execute("select id from rooms where id=1").fetchone())
                self.assertNotIn(late, path.read_bytes())
        self.assertEqual(response["event"], "notice")
        self.assertEqual(response["op"], "part")
        self.assertIn("上传已停止", response["text"])

    def test_trash_pauses_upload_and_restore_allows_resuming_the_same_bytes(self):
        upload = dict(text="附件.txt", shared=False, sha256=hashlib.sha256(b"ab").hexdigest())
        with self.running(self.base / "data") as connect:
            a, b = connect("alpha"), connect("beta")
            self.assertEqual(a("upload", "upload_offset", **upload)["offset"], 0)
            self.assertEqual(a("part", "upload_offset", text="YQ==", id=1)["offset"], 1)
            b("move", "ready", text="trash")
            self.assertEqual(a("part", "notice", "upload_offset", id=2, text="Yg==")["event"], "notice")
            b("move", "ready", text="inbox")
            a("open", "ready")
            self.assertEqual(a("upload", "upload_offset", **upload)["offset"], 1)
            self.assertEqual(a("part", "upload_offset", id=2, text="Yg==")["offset"], 2)
            b("move", "ready", text="trash")
            self.assertEqual(a("commit", "notice", "upload_failed", id=2)["event"], "notice")
            b("move", "ready", text="inbox")
            a("open", "ready")
            self.assertEqual(a("upload", "upload_offset", **upload)["offset"], 2)
            a("commit", "transferred", id=2)
        with pa.database(self.path) as db:
            self.assertEqual(db.execute("select data from parts order by idx").fetchall(), [(b"a",), (b"b",)])

    def test_cancel_after_navigation_and_failed_commit_leave_no_resumable_bytes(self):
        upload = dict(text="草稿.txt", shared=False, sha256=hashlib.sha256(b"ab").hexdigest())
        with self.running(self.base / "data") as connect:
            a = connect("alpha")
            self.assertEqual(a("upload", "upload_offset", **upload)["offset"], 0)
            self.assertEqual(a("part", "upload_offset", text="YQ==", id=1)["offset"], 1)
            a("open", "ready", id=0)
            a("abort", "upload_failed")
            self.assertEqual(a("part", "notice", id=2, text="Yg==")["op"], "part")
            a("open", "ready")
            self.assertEqual(a("upload", "upload_offset", **upload)["offset"], 0)
            self.assertEqual(a("part", "upload_offset", text="YWM=", id=2)["offset"], 2)
            a("commit", "upload_failed", id=2)
            self.assertEqual(a("upload", "upload_offset", **upload)["offset"], 0)
            a("abort", "upload_failed")
        with pa.database(self.path) as db:
            self.assert_cleared(db, "assets", "uploads", "drafts_owner", "parts")

    def test_copy_removes_preexisting_orphans_on_both_backup_and_restore(self):
        self.seed("INSERT INTO parts(asset,data) VALUES(99,x'4142')")
        self.backup()
        snap = self.snap / pa.DB
        with pa.database(snap, True) as db:
            self.assert_cleared(db, "parts")
        # Even a valid same-version snapshot may already contain a detached block.
        with contextlib.closing(sqlite3.connect(snap)) as db, db:
            db.execute("INSERT INTO parts(asset,data) VALUES(99,x'4344')")
        manifest = self.snap / "manifest.json"
        meta = json.loads(manifest.read_text(encoding="utf-8"))
        meta["sha256"] = pa.digest(snap)
        manifest.write_text(json.dumps(meta), encoding="utf-8")
        pa.restore(self.snap, self.target)
        with pa.database(self.target / "data" / pa.DB) as db:
            self.assert_cleared(db, "parts")
        with pa.database(self.path) as db:
            self.assertEqual(db.execute("select data from parts").fetchall(), [(b"AB",)])

    def test_cancel_after_restore_returns_files_to_the_cancelling_device(self):
        self.seed("""
            INSERT INTO assets(id,project,room,name,kind) VALUES(1,1,1,'图纸','text');
            INSERT INTO parts(asset,data) VALUES(1,x'41');
            INSERT INTO drafts_owner VALUES(1,'private-phone');
            INSERT INTO waiting(id,room,body) VALUES(1,1,'上一条');
            INSERT INTO reply_files VALUES(1,1);
        """)
        self.backup()
        pa.restore(self.snap, self.target)
        pa.review_restore(self.base, self.target, pa.review_restore(self.base, self.target)["code"])
        data = self.target / "data"
        with self.running(data) as connect:
            command = connect("new-device")
            head = command("queue_view", "queue_item", position=0)
            self.assertEqual(head["text"], "上一条")
            reply = command("queue_cancel", "queue_item", position=0, stamp=head["stamp"], message=1)
            self.assertEqual(reply["returned"], 1)
        self.start(self.target)
        with pa.database(data / pa.DB, True) as db:
            self.assertEqual(db.execute("select * from drafts_owner").fetchall(), [(1, "new-device")])
            self.assertEqual(db.execute("select turn from assets where id=1").fetchone(), (None,))
            self.assert_cleared(db, "reply_files", "waiting")

    def test_no_stale_model_files_incomplete_imports_or_automatic_requests(self):
        history = self.base / "codex/sessions/2026/12/21"
        history.mkdir(parents=True)
        (history / "rollout-2026-12-21T10-20-30-00000000-0000-0000-0000-000000000000.jsonl").write_text("old")
        self.seed("""
            INSERT INTO old_packs(id,device,sha,phase) VALUES
              (1,'private-phone','one','ready'),(2,'private-phone','two','read');
            INSERT INTO old_parts(pack,data) VALUES(2,x'ffee');
            INSERT INTO old_data(id,pack,source,kind,uid,revision,project,chat,ordinal,selected,title,body,
              stamp,role,state,node,parent,original,digest,size,hint)
              SELECT id,id,'src','file','uid'||id,'v','','',0,0,'','','','','','','','',sha,2,0 FROM old_packs;
            INSERT INTO old_bytes VALUES('one',0,x'aaaa'),('two',0,x'bbbb');
            INSERT INTO assets(id,project,name,kind) VALUES(1,1,'url','text'),(2,1,'notes','text');
            INSERT INTO source_tasks(asset,source,state) VALUES(1,'url','extract'),(2,'document','review');
            INSERT INTO conversions(pdf,running,status) VALUES(2,1,'queued');
        """)
        self.backup()
        self.assertEqual({p.name for p in self.snap.iterdir()}, {pa.DB, "manifest.json"})
        with pa.database(self.snap / pa.DB, True) as db:
            self.assertEqual(db.execute("select phase,device from old_packs").fetchall(), [("ready","backup-1")])
            self.assertEqual(db.execute("select digest from old_bytes").fetchall(), [("one",)])
            self.assert_cleared(db, "old_parts")
            self.assertEqual(db.execute("select state from source_tasks order by asset").fetchall(),
                             [("unreadable",), ("indexed",)])
            self.assertEqual(db.execute("select running from conversions").fetchone(), (0,))

    def test_reject_other_releases_even_when_the_schema_matches(self):
        self.backup()
        meta = self.snap / "manifest.json"
        original = json.loads(meta.read_text())
        for bad in (dict(original, preview="other"), {"format": 1, "files": {pa.DB: original["sha256"]}}):
            meta.write_text(json.dumps(bad))
            with self.assertRaises(ValueError):
                pa.restore(self.snap, self.target)
            self.assertFalse(self.target.exists())
        with contextlib.closing(sqlite3.connect(self.snap / pa.DB)) as db:
            db.executescript("update runtime set service='other'")
        meta.write_text(json.dumps(dict(original, sha256=pa.digest(self.snap / pa.DB))))
        with self.assertRaises(ValueError):
            pa.restore(self.snap, self.target)
        self.assertFalse(self.target.exists())

    def test_refuse_old_database_without_mutation(self):
        for schema in (0,3,4,99):
            self.seed(f"pragma user_version={schema}")
            before = pa.digest(self.path)
            with self.assertRaises(ValueError):
                self.backup()
            self.assertEqual(pa.digest(self.path), before)
            self.assertFalse(self.snap.exists())

    def test_running_process_overwrite_traversal_and_partial_restore_are_refused(self):
        with pa.stopped(self.base), self.assertRaises(BlockingIOError):
            self.backup()
        self.backup()
        with self.assertRaises(ValueError):
            self.backup()
        with self.assertRaises(ValueError):
            pa.restore(self.snap, self.base)
        extra = self.snap / "extra"
        extra.symlink_to(self.path)
        with self.assertRaises(ValueError):
            pa.verify(self.snap)
        extra.unlink()
        (self.snap / pa.DB).write_bytes(b"corrupt")
        with self.assertRaises(ValueError):
            pa.restore(self.snap, self.target)
        self.assertFalse(self.target.exists())


if __name__ == "__main__":
    unittest.main()
