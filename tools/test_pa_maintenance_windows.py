"""Drive the installed Windows setup protocol. No real profile, network or model."""
import contextlib
import json
import os
from pathlib import Path
import shutil
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import unittest

if os.name != "nt":
    raise unittest.SkipTest("Windows desktop host")

import pa_maintenance as pa
from test_pa_maintenance_portable import ORIGINALS, service

TOOLS = Path(__file__).resolve().parent


class WindowsHost(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        binary = service()
        tmp = tempfile.TemporaryDirectory(prefix="备份 host ")
        cls.addClassCleanup(tmp.cleanup)
        cls.bundle = Path(tmp.name) / "app" / "host"
        cls.bundle.mkdir(parents=True)
        sys.path.insert(0, str(TOOLS / "preview"))
        try:
            from windows import HOST_FILES, contents
        finally:
            sys.path.pop(0)
        assert "host/pa_maintenance.py" in contents(["host/" + n for n in HOST_FILES])
        for name in HOST_FILES:
            shutil.copyfile(TOOLS / name, cls.bundle / name)
        cls.exe = cls.bundle / "agent-chat-service.exe"
        shutil.copyfile(binary, cls.exe)
        # A local version probe that exits on every model request.
        subprocess.run(["rustc", "-", "--crate-name", "fixture", "-o", cls.bundle / "codex.exe"],
                       input=b'fn main(){if std::env::args().nth(1).as_deref()==Some("--version"){'
                             b'println!("codex-cli 0.179.0");}}', check=True)

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="新电脑 ")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.base = self.root / "host"
        self.copy = self.root / "host-恢复/1"
        self.env = dict(SystemRoot=os.environ["SystemRoot"],
                        PATH=os.pathsep.join((str(self.bundle), str(Path(sys.executable).parent))),
                        PA_SERVER_HOME=str(self.base), TEMP=tmp.name, TMP=tmp.name, LOCALAPPDATA=tmp.name,
                        USERPROFILE=tmp.name, HOME=tmp.name, CODEX_HOME=str(self.root / "empty-model"))
        self.addCleanup(self.stop)

    def stop(self):
        for home in (self.copy, self.base):
            if (home / "data/owner.addr").exists() and self.live(home):
                subprocess.run([self.exe, "--setup", "settings"], env=dict(self.env, PA_SERVER_HOME=str(home)),
                               input=b"1\n1\n0\n", capture_output=True, timeout=20)

    def live(self, home):
        result = subprocess.run([self.exe, "--status", home / "data"], env=self.env,
                                capture_output=True, timeout=8)
        return result.returncode == 0

    def wizard(self, *answers, role="settings"):
        events = []
        steps = iter(answers)
        with subprocess.Popen([self.exe, "--setup", role], env=self.env, cwd=self.root,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf8") as child:
            timer = threading.Timer(70, child.kill)
            timer.start()
            try:
                for line in child.stdout:
                    event = json.loads(line)
                    events.append(event)
                    if event["kind"] in ("folder", "choose"):
                        if event.get("title") == "选择联网方式":
                            answer = event["choices"].index("直接连接") + 1
                        else:
                            answer = next(steps, None)
                        self.assertIsNotNone(answer, event)
                        print(answer, file=child.stdin, flush=True)
            finally:
                timer.cancel()
                child.stdin.close()
            self.assertEqual(child.wait(timeout=5), 0)
        log = "\n".join(f"{e.get('title','')} {e.get('body','')}" for e in events)
        self.assertEqual(events[-1]["kind"], "done", log)
        self.assertEqual(list(steps), [], log)
        if role == "desktop":
            self.assertTrue(any(e["kind"] == "connect" and e.get("ticket") for e in events), log)
        return log

    def seed(self):
        self.assertIn("备份与恢复", self.wizard(0, role="restore"))
        db = self.base / "data" / pa.DB
        subprocess.run([self.exe, "--check-store", db.parent], env=self.env, check=True, capture_output=True)
        with contextlib.closing(sqlite3.connect(db)) as conn:
            conn.executescript(ORIGINALS + """
                INSERT INTO devices VALUES('phone-secret','phone',0,0);
                INSERT INTO assets(id,project,name,kind) VALUES(13,7,'未传完','loading');
                INSERT INTO parts(asset,data) VALUES(13,x'414243');
                INSERT INTO uploads VALUES(13,'phone-secret','partial-digest');
            """)
        (self.base / "codex/auth.json").write_bytes(b"synthetic-account")
        return db

    def test_stalled_handshake_and_busy_store_never_offer_start(self):
        db = self.seed()
        config = (self.base / "host.json").read_bytes()
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen()
            # TCP accepts the connection, but the owner hasn't acknowledged it.
            (db.parent / "owner.addr").write_text(
                f"{listener.getsockname()[1]} {pa.VERSION} {'b' * 32}", encoding="ascii")
            self.assertIn("暂未响应", self.wizard(0))
        with pa.stopped(self.base):
            self.assertIn("尚未释放数据目录", self.wizard(0))
        self.assertIn("已暂停", self.wizard(0))
        self.assertEqual((self.base / "host.json").read_bytes(), config)

    def test_export_review_cancel_restart_switch_and_pause(self):
        db = self.seed()
        before = pa.snapshot_digest(db)
        snap = self.root / f"PersonalAgent-{pa.VERSION}-1"
        self.wizard(6, 1, "", 0, 0)
        self.assertFalse(snap.exists())
        log = self.wizard(6, 1, self.root, 1, 1, 2, snap, 1, 0, 0)
        self.assertIn("已导出并通过校验", log)
        self.assertIn("备份通过校验", log)
        self.assertEqual(before, pa.snapshot_digest(db))
        self.assertEqual(set(p.name for p in snap.iterdir()), {"manifest.json", pa.DB})
        self.assertNotIn(b"phone-secret", (snap / pa.DB).read_bytes())
        with contextlib.closing(sqlite3.connect(db)) as conn:
            conn.executescript("UPDATE material_pins SET asset=11; UPDATE version_groups SET selected=12;")
        before = pa.snapshot_digest(db)
        log = self.wizard(6, 3, snap, 1, 0, 1, 0, 0)
        self.assertIn("会话锁定", log)
        self.assertIn("副本 · 项目 7 → 原件 11", log)
        self.assertFalse((self.copy / "host.json").exists())
        self.assertFalse((self.base / "active-copy.json").exists())
        self.assertNotEqual(subprocess.run([self.exe, "--check-store", self.copy / "data"],
                            env=self.env, capture_output=True).returncode, 0)
        log = self.wizard(6, 4, 1, 1, 1)
        self.assertIn("工作区已启动", log)
        self.assertEqual(before, pa.snapshot_digest(db))
        self.assertTrue(self.live(self.copy))
        self.assertFalse((self.copy / "codex/auth.json").exists())
        self.assertNotEqual((self.copy / "bin/instance").read_bytes(), (self.base / "bin/instance").read_bytes())
        with self.assertRaises(BlockingIOError):
            pa.backup(self.copy, self.root / "busy")
        self.assertIn("恢复副本 1", self.wizard(6, 0, 1, 1, 0))
        self.assertFalse(self.live(self.copy))
        with pa.database(self.copy / "data" / pa.DB) as copy:
            self.assertEqual(copy.execute("SELECT count(*) FROM devices").fetchone(), (0,))
            self.assertEqual(copy.execute("SELECT asset FROM parts ORDER BY asset").fetchall(), [(11,), (12,)])
            self.assertEqual(copy.execute("SELECT asset FROM material_pins").fetchone(), (12,))
        self.assertEqual(pa.snapshot_digest(db), before)
        with pa.database(db) as current:
            self.assertEqual(current.execute("SELECT data FROM parts WHERE asset=13").fetchone(), (b"ABC",))
        self.assertIn("正在启动主服务", self.wizard(1, 0))
        self.assertTrue(self.live(self.copy))
        self.assertIn("原工作区", self.wizard(6, 4, 1, 1, 1, 1))
        self.assertTrue(self.live(self.base))
        self.assertFalse(self.live(self.copy))
        self.wizard(1, 1, 0)
        self.assertEqual((self.base / "codex/auth.json").read_bytes(), b"synthetic-account")

    def test_restore_first_run_without_login(self):
        source = self.root / "other"
        db = source / "data" / pa.DB
        subprocess.run([self.exe, "--check-store", db.parent], env=self.env, check=True, capture_output=True)
        with contextlib.closing(sqlite3.connect(db)) as conn:
            conn.executescript(ORIGINALS)
        snap = self.root / "snapshot"
        pa.backup(source, snap)
        log = self.wizard(2, snap, 1, 1, 1, role="restore")
        self.assertIn("这台电脑尚无原库", log)
        self.assertIn("工作区已启动", log)
        self.assertTrue(self.live(self.copy))
        self.assertFalse((self.base / "data" / pa.DB).exists())
        self.assertIn("登录 ChatGPT", self.wizard(3, role="desktop"))
        exported = self.root / f"PersonalAgent-{pa.VERSION}-1"
        self.assertIn("暂停主服务？", self.wizard(6, 1, self.root, 1, 0, 0, 0))
        self.assertFalse(exported.exists())
        self.assertTrue(self.live(self.copy))
        self.assertIn("已导出并通过校验", self.wizard(6, 1, self.root, 1, 1, 1, 0, 0))
        pa.verify(exported)
        self.assertTrue(self.live(self.copy))
        self.assertIn("恢复副本 1", self.wizard(6, 0, 1, 1, 0))
        self.assertFalse(self.live(self.copy))
        self.assertIn("正在启动主服务", self.wizard(1, 0))
        self.assertTrue(self.live(self.copy))
        self.wizard(1, 1, 0)

    def test_wrong_version_corruption_and_unavailable_port(self):
        db = self.seed()
        before = pa.snapshot_digest(db)
        snap = self.root / "snapshot"
        pa.backup(self.base, snap)
        manifest = snap / "manifest.json"
        meta = json.loads(manifest.read_text())
        manifest.write_text(json.dumps(dict(meta, preview="earlier")))
        self.assertIn("仅可恢复同版", self.wizard(6, 3, snap, 1, 1, 0))
        self.assertFalse(self.copy.exists())
        manifest.write_text(json.dumps(meta))
        self.wizard(6, 3, snap, 1, 1, 1)
        self.wizard(1, 1, 0)
        addr = json.loads((self.base / "host.json").read_text())["access"]["listen"][0]
        with socket.socket() as busy:
            busy.bind(("127.0.0.1", int(addr.split(":")[-1])))
            busy.listen()
            self.assertIn("已保留之前的选择", self.wizard(6, 4, 1, 1, 1, 0))
            self.assertIn("恢复副本 1", self.wizard(6, 0, 0))
        self.assertEqual(before, pa.snapshot_digest(db))
        with (snap / pa.DB).open("ab") as damaged:
            damaged.write(b"damage")
        self.assertIn("校验失败", self.wizard(6, 2, snap, 1, 0))
        self.assertIn("原工作区", self.wizard(6, 4, 1, 1, 1))
        self.wizard(1, 1, 0)
