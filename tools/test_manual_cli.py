"""Manual Linux install. The fixture records sign-in attempts but never logs in."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import unittest

if sys.platform != "linux":
    raise unittest.SkipTest("Linux server launcher")

import pa_maintenance as pa


class ManualCLI(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name)
        self.base = self.home / "独立 服务"
        self.tools = self.home / "命令 目录"
        self.tools.mkdir()
        self.env = dict(HOME=temp.name, PATH=f"{self.tools}:/usr/bin:/bin", LANG="C.UTF-8",
                        PA_SERVER_HOME=str(self.base), OPENAI_API_KEY="synthetic")
        app = self.home / "service"
        app.write_text('#!/bin/sh\necho "$@"\n')
        pa.install(self.base, app, packaged=False)
        self.cli = self.tools / "codex"
        self.calls = self.tools / "calls"
        self.fixture("codex-cli 0.178.0")

    def fixture(self, banner, code=0):
        self.cli.write_text(f'''#!/usr/bin/python3 -IB
import json, os, sys
from pathlib import Path
home = Path(os.environ["CODEX_HOME"])
with Path(__file__).with_name("calls").open("a", buffering=1) as calls:
    print(sys.argv[1], file=calls)
    if sys.argv[1:] == ["--version"]:
        assert not os.getenv("OPENAI_API_KEY") and not (home / ".pa-service").exists()
        print({banner!r})
        sys.exit({code})
    elif sys.argv[1:] == ["login"]:
        print(home)
        print(sys.stdin.read(), end="")
    else:
        assert sys.argv[1:] == ["app-server", "--stdio"]
        # Emulate a component that ignores the isolation challenge.
        for line in sys.stdin:
            request = json.loads(line)
            print(request["method"], file=calls)
            if "id" in request:
                print(json.dumps(dict(id=request["id"], result=dict())), flush=True)
''')
        self.cli.chmod(0o700)

    def invoke(self, *args, **settings):
        return subprocess.run([self.base / "bin/pa", *args], env=dict(self.env, **settings),
                              input="input\n", text=True, capture_output=True, timeout=12)

    def test_old_cli_stops_before_login_and_explains_both_options(self):
        result = self.invoke("login")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.calls.read_text().splitlines(), ["--version"])
        for hint in ("0.178.0", "0.179.0", "正式版", "回复", "pa menu", "PATH", "pa login"):
            self.assertIn(hint, result.stderr)
        self.assertFalse((self.base / "host.json").exists())

    def test_missing_cli_offers_the_wizard(self):
        self.cli.unlink()
        for name in ("readlink", "dirname", "cat", "python3"):
            (self.tools / name).symlink_to(shutil.which(name))
        result = self.invoke("login", PATH=str(self.tools))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("找不到 Codex CLI", result.stderr)
        self.assertIn("pa menu", result.stderr)

    def test_stable_cli_keeps_login_input_and_private_home(self):
        home = self.home / "模型 目录"
        for version in ("0.179.0", "0.179.1+linux.x86-64", "1.0.0"):
            with self.subTest(version=version):
                self.fixture(f"codex-cli {version}")
                result = self.invoke("login", PA_CODEX_HOME=str(home))
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stdout.splitlines(), [str(home), "input"])
                self.assertTrue((home / ".pa-service").is_file())
        self.assertEqual(self.calls.read_text().splitlines(), ["--version", "login"] * 3)

    def test_unknown_program_prerelease_and_failed_probe_do_not_start_login(self):
        for banner, code in (("codex-cli 0.180.0-alpha.1", 0), ("codex-cli 0.0179.0", 0),
                             ("codex-app-server 0.179.0", 0), ("codex-cli 0.179.0", 1),
                             ("codex-cli 0.179.0\nprivate-output", 0)):
            with self.subTest(banner=banner, code=code):
                self.fixture(banner, code)
                result = self.invoke("login")
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("pa menu", result.stderr)
                self.assertNotIn("private-output", result.stderr)
        self.assertNotIn("login", self.calls.read_text())

    def test_old_cli_still_allows_foreground_use_and_non_model_commands(self):
        result = self.invoke("start")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("--listen", result.stdout)
        self.assertIn("0.178.0", result.stderr)
        self.assertIn("pa menu", result.stderr)
        self.calls.unlink()
        self.assertIn("--status", self.invoke("status").stdout)
        self.assertIn("--setup server", self.invoke("menu").stdout)
        self.assertIn("--listen", self.invoke("start", PA_MODEL_CLI="/fixture").stdout)
        self.assertFalse(self.calls.exists())

    @unittest.skipUnless(os.getenv("PA_TEST_NATIVE_EXECUTOR"), "set PA_TEST_NATIVE_EXECUTOR to the service")
    def test_offline_host_backs_up_without_rechecking_an_unusable_cli(self):
        shutil.copyfile(os.environ["PA_TEST_NATIVE_EXECUTOR"], self.base / "bin/agent-chat-service")
        self.env["PA_LISTEN"] = "127.0.0.1:0"
        self.assertNotEqual(self.invoke("login").returncode, 0)
        with subprocess.Popen([self.base / "bin/pa", "start"], env=self.env, cwd=self.home,
                              stderr=subprocess.PIPE, text=True) as host:
            try:
                deadline = time.monotonic() + 15
                while not (self.base / "data/owner.addr").is_file():
                    self.assertIsNone(host.poll())
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(.05)
                result = self.invoke("status")
                self.assertEqual(result.returncode, 0, result)
                self.assertIn("正在运行", result.stdout)
                self.assertIn("工具隔离未就绪", result.stdout)
            finally:
                host.terminate()
                _, stderr = host.communicate(timeout=8)
        self.assertIn("0.178.0", stderr)
        self.assertEqual(self.calls.read_text().splitlines(), [
            "--version", "--version", "app-server", "initialize", "initialized", "thread/start"])
        self.calls.unlink()
        backup = self.home / "snapshot"
        for verb in ("backup", "verify"):
            result = self.invoke(verb, backup)
            self.assertEqual(result.returncode, 0, result)
        self.assertFalse(self.calls.exists())

    def test_managed_host_bypasses_path_cli(self):
        (self.base / "host.json").write_text("{}")
        self.assertEqual(self.invoke("login").stdout.strip(), "--setup login")
        self.assertEqual(self.invoke("start").stdout.strip(), "--setup managed")
        self.assertFalse(self.calls.exists())
