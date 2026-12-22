"""Exercise the actual setup protocol in a new profile. No network or account."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

if sys.platform != "linux":
    raise unittest.SkipTest("Linux setup, private command fixtures and pseudo-terminal")

import pty
import pa_maintenance as pa


CLI = r'''#!/usr/bin/python3 -I
from pathlib import Path
import json, os, sys
assert not os.getenv("OPENAI_API_KEY") and not os.getenv("CODEX_API_KEY")
base = Path(os.environ["CODEX_HOME"])
if sys.argv[1:] == ["--version"]:
    print("codex-app-server 0.179.0" if Path(sys.argv[0]).name == "codex-app-server" else "codex-cli 0.179.0")
    sys.exit(0)
assert base == Path(os.environ["PA_SERVER_HOME"]) / "codex"
assert (base / ".pa-service").is_file()
assert not os.getenv("HTTPS_PROXY") and not os.getenv("ALL_PROXY")
account = base / "simulated-login"
slim = Path(sys.argv[0]).name == "codex-app-server"
assert sys.argv[1:] == (["--listen", "stdio://"] if slim else ["app-server", "--stdio"])
for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    op = request.get("method")
    reply = {"id": request["id"], "result": {}}
    if op == "account/login/start":
        (base / "login-pid").write_text(str(os.getpid()))
        kind = request["params"]["type"]
        payload = dict(type=kind, loginId="ours")
        if kind == "chatgpt":
            payload.update(authUrl="https://auth.openai.com/oauth/authorize?state=private")
        else:
            assert kind == "chatgptDeviceCode"
            payload.update(verificationUrl="https://auth.openai.com/codex/device", userCode="TEST-1234")
        print(json.dumps(dict(id=request["id"], result=payload)), flush=True)
        print(json.dumps(dict(method="account/login/completed", params=dict(loginId="other", success=False))), flush=True)
        if not (base / "simulate-wait").is_file():
            account.write_text("test")
            print(json.dumps(dict(method="account/login/completed", params=dict(loginId="ours", success=True))), flush=True)
        continue
    if op == "account/login/cancel":
        assert request["params"]["loginId"] == "ours"
        (base / "cancelled").touch()
    if op == "thread/start":
        reply = {"id": request["id"], "error":{"code":-32600,
            "message":"isolated dynamic tools need baseInstructions and developerInstructions"}}
    if op == "account/read" and account.is_file():
        reply["result"] = {"account":{"type":"chatgpt"}}
    print(json.dumps(reply), flush=True)
'''


class HostSetup(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        root = Path(__file__).resolve().parents[1]
        target = Path(os.environ.get("CARGO_TARGET_DIR", root / "target"))
        cls.binary = Path(os.environ.get("PA_TEST_NATIVE_EXECUTOR", target / "debug/agent-chat-service"))
        if not cls.binary.is_file():
            subprocess.run(["cargo", "build", "--locked", "-p", "agent-chat-service"], cwd=root, check=True)
        if subprocess.check_output([cls.binary, "--version"], text=True).strip() != pa.VERSION:
            raise RuntimeError("Build the matching native service before testing setup")

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.home = Path(folder.name)
        self.base = self.home / "工作区 1"
        self.path = self.home / "tools"
        self.path.mkdir()
        self.env = dict(HOME=str(self.home), LANG="C.UTF-8", PATH=str(self.path),
                        PA_SERVER_HOME=str(self.base), CODEX_HOME=str(self.home / "unrelated"),
                        OPENAI_API_KEY="test", CODEX_API_KEY="test", ALL_PROXY="https://example.invalid")
        self.cache = self.home / f".{self.base.name}-support-{pa.VERSION}"
        self.host = self.base / "bin/agent-chat-service"
        self.command = self.base / "bin/pa"
        self.addCleanup(self.stop)

    def wizard(self, role, *answers):
        result = subprocess.run([self.binary, "--setup", role], env=self.env,
                                input="".join(str(v) + "\n" for v in answers), text=True,
                                capture_output=True, timeout=35, check=True)
        return [json.loads(line) for line in result.stdout.splitlines()]

    def installed(self):
        pa.install(self.base, self.binary, packaged=False)
        (self.path / "codex").write_text(CLI)
        (self.path / "codex").chmod(0o700)
        (self.path / "python3").symlink_to(sys.executable)

    def state(self):
        return subprocess.run([self.host, "--status", self.base / "data"], env=self.env,
                              text=True, capture_output=True, timeout=10)

    def stop(self):
        if (self.base / "data/owner.addr").exists() and self.state().returncode == 0:
            result = self.wizard("settings", 1, 1, 0)
            self.assertEqual(result[-1]["kind"], "done")
            self.assertNotEqual(self.state().returncode, 0)

    def test_empty_path_offers_only_missing_components_and_never_downloads_on_cancel(self):
        for with_python in (False, True):
            if with_python:
                (self.path / "python3").symlink_to(sys.executable)
            messages = self.wizard("desktop", 3, 1, 0)
            choices = [m for m in messages if m["kind"] == "choose"]
            self.assertEqual([v["title"] for v in choices], ["准备主服务组件", "离线准备", "准备主服务组件"])
            self.assertIn("Codex App Server", choices[0]["body"])
            self.assertIn("69.1 MB", choices[0]["body"])
            self.assertEqual("Python" in choices[0]["body"], not with_python)
            self.assertEqual(messages[-1]["kind"], "done")
            self.assertFalse(self.base.exists())
            self.assertEqual([p.name for p in self.cache.iterdir()], [".owner"])

    def test_local_archive_is_checked_and_not_silently_replaced(self):
        (self.path / "python3").symlink_to(sys.executable)
        file = self.home / "codex-app-server-x86_64-unknown-linux-musl.zst"
        file.write_bytes(b"interrupted")
        self.env["PA_SETUP_ARCHIVES"] = str(self.home)
        messages = self.wizard("desktop", 1, 0)
        choices = [m for m in messages if m["kind"] == "choose"]
        self.assertEqual(choices[0]["choices"][0], "安装本地组件")
        self.assertEqual(choices[1]["title"], "组件暂未就绪")
        self.assertIn("文件大小不符",choices[1]["body"])
        self.assertIn("改为在线下载 · 69.1 MB",choices[1]["choices"])
        self.assertEqual(file.read_bytes(), b"interrupted")
        self.assertFalse(self.base.exists())

    def login_window(self, cancel=False, device=False):
        with subprocess.Popen([self.binary, "--setup", "signin"], env=self.env,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              text=True) as proc:
            try:
                line = json.loads(proc.stdout.readline())
                self.assertEqual(line["choices"], ["打开浏览器登录", "用手机或另一台电脑登录"])
                proc.stdin.write("2\n" if device else "1\n")
                proc.stdin.flush()
                self.assertEqual(json.loads(proc.stdout.readline())["kind"], "progress")
                self.assertEqual(json.loads(proc.stdout.readline())["kind"], "login")
                progress = json.loads(proc.stdout.readline())
                self.assertEqual(progress["kind"], "login")
                self.assertTrue(progress["cancel"])
                if device:
                    self.assertIn("TEST-1234", progress["body"])
                    self.assertIsNone(progress.get("open"))
                else:
                    self.assertIn("state=private", progress["open"])
                    self.assertNotIn("state=private", progress["body"])
                if cancel:
                    pid = int((self.base / "codex/login-pid").read_text())
                    proc.stdin.write("0\n")
                    proc.stdin.flush()
                    self.assertEqual(json.loads(proc.stdout.readline())["title"], "登录 ChatGPT")
                    proc.stdin.write("0\n")
                    proc.stdin.flush()
                self.assertEqual(proc.wait(timeout=15), 0)
                if cancel:
                    self.assertFalse(Path(f"/proc/{pid}").exists())
                return [json.loads(s) for s in proc.stdout]
            finally:
                if proc.poll() is None:
                    proc.terminate()

    def test_repair_reuses_valid_saved_paths_even_if_the_launcher_has_a_different_path(self):
        self.installed()
        self.wizard("desktop", 0)
        before = (self.base / "host.json").read_bytes()
        self.env["PATH"] = ""
        result = self.wizard("settings", 5, 1, 0)
        self.assertEqual([m["title"] for m in result if m["kind"] == "choose"],
                         ["主服务管理", "运行组件已就绪", "主服务管理"])
        self.assertEqual((self.base / "host.json").read_bytes(), before)

    def test_configured_listener_rejects_other_directory_before_opening_store(self):
        self.installed()
        self.wizard("desktop", 0)
        other = self.home / "另一个工作区"
        other.mkdir()
        result = subprocess.run([self.host, "--listen", other, "--configured"],
                                env=self.env, text=True, capture_output=True, timeout=10)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("主服务目录与入口设置不匹配", result.stderr)
        self.assertFalse(list(other.iterdir()))

    def test_standalone_device_code_is_usable_without_a_cli(self):
        self.installed()
        (self.path / "codex").rename(self.path / "codex-app-server")
        prompts = self.wizard("desktop", 0)
        self.assertTrue(any("不用下载" in m.get("body", "") for m in prompts))
        self.assertEqual(self.login_window(device=True)[-1]["kind"], "done")
        self.assertTrue((self.base / "codex/simulated-login").exists())
        self.assertEqual(self.wizard("desktop")[-2]["kind"], "connect")
        self.assertIn("模型已连接", self.state().stdout)

    def test_cancel_browser_closes_login_callback(self):
        self.installed()
        self.wizard("desktop", 0)
        (self.base / "codex/simulate-wait").touch()
        self.assertEqual(self.login_window(True)[-1]["kind"], "done")
        self.assertTrue((self.base / "codex/cancelled").exists())
        self.assertFalse((self.base / "codex/simulated-login").exists())
        self.assertFalse((self.base / "data/owner.addr").exists())

    def test_managed_service_uses_pause_preference_and_rolls_back_on_failure(self):
        self.installed()
        self.wizard("desktop", 3)
        env = dict(self.env, PATH=f"{self.path}:/usr/bin:/bin")
        stub = self.path / "systemctl"
        stub.write_text('#!/bin/sh\ncase "$*" in *restart*) exit 1;; esac\n')
        stub.chmod(0o700)
        result = subprocess.run([self.command, "enable"], env=env, capture_output=True, timeout=20)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.state().returncode, 0, "Failed handoff should restore the running host")
        stub.write_text("#!/bin/sh\nexit 0\n")
        subprocess.run([self.command, "disable"], env=env, check=True, timeout=20)
        self.assertNotEqual(self.state().returncode, 0)
        subprocess.run([self.command, "start"], env=dict(env, PA_LOGIN_START="1"), check=True, timeout=10)
        self.assertNotEqual(self.state().returncode, 0)

    def test_cancel_reuse_login_pause_and_certificate_matched_restart(self):
        self.installed()
        first = self.wizard("desktop", 0)
        self.assertEqual(first[-2]["title"], "登录 ChatGPT")
        self.assertFalse((self.base / "data/owner.addr").exists())
        self.assertFalse(any(m["kind"] == "connect" for m in first))
        second = self.wizard("desktop", 3)
        self.assertEqual(second[-2]["kind"], "connect")
        self.assertTrue(second[-2]["ticket"].startswith("pa1 127.0.0.1:"))
        self.assertIn("尚未确认登录", self.state().stdout)
        login = self.login_window()
        self.assertEqual(login[-1]["kind"], "done")
        self.assertIn("模型已连接", self.state().stdout)
        self.assertFalse((self.home / "unrelated").exists())
        import hashlib
        pin = hashlib.sha256((self.base / "data/server.der").read_bytes()).hexdigest()
        self.stop()
        self.wizard("resume", pin)
        self.assertNotEqual(self.state().returncode, 0, "A pause must survive reopening the window")
        self.wizard("activate")
        self.assertEqual(self.state().returncode, 0)
        self.stop()
        path = self.base / "host.json"
        conf = json.loads(path.read_text())
        conf["automatic"] = True
        path.write_text(json.dumps(conf))
        self.wizard("resume", "0" * 64)
        self.assertNotEqual(self.state().returncode, 0, "Another profile must not start the host")
        self.wizard("resume", pin)
        self.assertIn("模型已连接", self.state().stdout)

    def test_terminal_resolves_a_symlink_and_refuses_someone_elses_service(self):
        self.installed()
        self.wizard("desktop", 0)
        link = self.home / "pa"
        link.symlink_to(self.command)
        env = dict(self.env, PATH=f"{self.path}:/usr/bin:/bin")
        # Never contact the user's actual systemd manager.
        stub = self.path / "systemctl"
        stub.write_text('#!/bin/sh\nprintf "%s\\n" "$*" >> "$HOME/unit-actions"\n')
        stub.chmod(0o700)
        unit = self.home / ".config/systemd/user/personal-agent-chat.service"
        unit.parent.mkdir(parents=True)
        unit.write_text('# Personal Agent managed unit\nExecStart="/unrelated/bin/pa" start\n')
        original = unit.read_bytes()
        for action in ("enable", "disable"):
            result = subprocess.run([link, action], env=env, capture_output=True, timeout=10)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(unit.read_bytes(), original)
        self.assertNotIn("restart", (self.home / "unit-actions").read_text())
        (self.path / "ss").symlink_to("/bin/false")
        master, slave = pty.openpty()
        try:
            with tempfile.TemporaryFile() as log:
                env.pop("PA_SERVER_HOME")
                with subprocess.Popen([link], stdin=slave, stdout=slave, stderr=log, env=env) as proc:
                    try:
                        os.write(master, b"0\n")
                        self.assertEqual(proc.wait(timeout=15), 0)
                        self.assertIn("登录 ChatGPT", os.read(master, 8192).decode())
                    finally:
                        if proc.poll() is None:
                            proc.terminate()
        finally:
            os.close(master)
            os.close(slave)
