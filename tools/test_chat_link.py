import io
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import Mock, patch

from chat_link import Cache, serve_client
import run_chat


class DevelopmentLauncher(unittest.TestCase):
    def test_fresh_store_does_not_open_a_login_or_other_releases_cache(self):
        with TemporaryDirectory() as root, patch.object(Path, "home", return_value=Path(root)), \
                patch("sys.argv", ["run_chat", "--data-dir", root]), \
                patch("run_chat.subprocess.run") as check, patch("run_chat.connect") as connect:
            check.return_value.stdout = (run_chat.PREVIEW + "\r\n").encode()
            run_chat.main()
            service, ui, profile, env = connect.call_args.args
            here = Path(root).resolve() / run_chat.PREVIEW
            self.assertEqual(Path(env["CODEX_HOME"]), here / "model")
            self.assertTrue((here / "model").is_dir())
            self.assertEqual(service[-2:], ["--stdio", str(here / "data")])
            self.assertFalse((here / "data").exists())
            self.assertEqual(profile.parent, Path(root) / ".personal-agent/clients" / run_chat.PREVIEW)
            self.assertEqual(check.call_args_list[0].args[0], [ui, "--version"])
            self.assertEqual(check.call_args_list[1].args[0], [service[0], "--version"])

    def test_remote_version_failure_stops_before_loading_any_cache(self):
        for option, target in [("--ssh", "dev"), ("--wsl", "/tmp/service")]:
            with patch("sys.argv", ["run_chat", option, target]), \
                    patch("run_chat.subprocess.run") as check, patch("run_chat.connect") as connect:
                check.side_effect = [
                    run_chat.subprocess.CompletedProcess([], 0, run_chat.PREVIEW.encode()),
                    run_chat.subprocess.CompletedProcess([], 0, b"other-preview"),
                ]
                with self.assertRaisesRegex(SystemExit, "同版"):
                    run_chat.main()
                connect.assert_not_called()
                self.assertEqual(check.call_args.args[0][-1], "--version")
                self.assertNotIn("--stdio", check.call_args.args[0])


    def test_remote_dev_logins_are_versioned_and_ssh_offline_can_open_drafts(self):
        home = f"$HOME/.local/share/pa-test/{run_chat.PREVIEW}/login"
        for option, target in [("--wsl", "/tmp/dev build"), ("--ssh", "dev")]:
            with patch("sys.argv", ["run_chat", option, target]), \
                 patch("run_chat.subprocess.run") as check, patch("run_chat.connect") as connect:
                good = run_chat.subprocess.CompletedProcess([], 0, run_chat.PREVIEW.encode())
                check.side_effect = [good, good if option == "--wsl" else
                                     run_chat.subprocess.CalledProcessError(255, "ssh")]
                run_chat.main()
                cmd = connect.call_args.args[0]
                self.assertIn(f'CODEX_HOME="{home}"', " ".join(cmd))
                self.assertEqual(cmd[-1], "--stdio")
                self.assertNotIn("personal-agent/", " ".join(cmd))

    def test_a_different_preview_after_disconnect_gets_no_attach_or_cached_history(self):
        # Drive the transport with an ordered stream of process events.
        client, first, changed = Mock(), Mock(), Mock()
        client.wait.return_value = 0
        def receiver(*, target, args, **options):
            _, inbox, process = args
            def start():
                if process is client:
                    return
                if process is first:
                    inbox.put((first, dict(event="preview", version=run_chat.PREVIEW)))
                    inbox.put((first, dict(event="history", active=2, project=1, turns=["local"])))
                    inbox.put((first, dict(event="ready")))
                    inbox.put((first, None))
                    inbox.put((client, dict(op="draft", text="offline draft")))
                else:
                    inbox.put((changed, dict(event="preview", version="another")))
                    inbox.put((changed, dict(event="history", active=2, project=1, turns=["foreign"])))
                    inbox.put((client, None))
            return Mock(start=start)

        with TemporaryDirectory() as root, patch("chat_link.threading.Thread", side_effect=receiver), \
             patch("chat_link.subprocess.Popen", side_effect=[first, changed]), \
             patch("chat_link.time.monotonic", side_effect=iter(range(0, 500, 2))):
            self.assertEqual(serve_client(["service"], client, Path(root), {}, resume=True), 0)
            self.assertEqual(json.loads(first.stdin.write.call_args.args[0])["op"], "attach")
            changed.stdin.write.assert_not_called()
            cache = Cache(Path(root), resume=True)
            try:
                self.assertEqual(cache.get("history1/2")["turns"], ["local"])
                self.assertEqual(cache.get("draft1/2"), "offline draft")
            finally:
                cache.db.close()
            events = [json.loads(call.args[0]) for call in client.stdin.write.call_args_list]
            self.assertTrue(any("版本不同" in row.get("text", "") for row in events))


class CacheTest(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.profile = Path(directory.name)
        self.cache = Cache(self.profile)
        self.addCleanup(self.cache.db.close)

    def test_ack_after_disconnect_preserves_new_draft(self):
        request = dict(op="queue", text="first")
        self.cache.outgoing(request)
        self.cache.outgoing(dict(op="draft", text="second"))
        reconnect = Cache(self.profile)
        self.addCleanup(reconnect.db.close)
        self.assertEqual(reconnect.attach()["pending"], request["key"])
        self.assertNotIn("text", reconnect.attach())
        ack = dict(event="accepted", key=request["key"])
        reconnect.incoming(ack)
        self.assertTrue(ack["preserve"])
        self.assertIsNone(reconnect.attach()["pending"])
        self.assertEqual(reconnect.get("draft0/0"), "second")

    def test_draft_and_history_scope(self):
        self.cache.incoming(dict(event="history", project=1, active=2, turns=["answer"]))
        self.cache.outgoing(dict(op="draft", text="local"))
        for project, room in [(1, 0), (0, 2), (1, 2)]:
            pipe = io.BytesIO()
            self.cache.offline(pipe, project, room)
            history = json.loads(pipe.getvalue().splitlines()[0])
            same = (project, room) == (1, 2)
            self.assertEqual(history["draft"], "local" if same else "")
            self.assertEqual(history["turns"], ["answer"] if same else [])

    def test_mobile_reattach_restores_location_before_offline_snapshot(self):
        phone = Cache(self.profile, resume=True)
        phone.incoming(dict(event="history", project=3, active=7, turns=["first"]))
        phone.outgoing(dict(op="draft", text="unsent"))
        phone.db.close()
        again = Cache(self.profile, resume=True)
        self.addCleanup(again.db.close)
        pipe = io.BytesIO()
        again.offline(pipe, again.project, again.room)
        self.assertEqual(again.attach()["id"], 7)
        self.assertEqual(again.attach()["project"], 3)
        self.assertEqual(json.loads(pipe.getvalue().splitlines()[0])["draft"], "unsent")
        desktop = Cache(self.profile)
        self.addCleanup(desktop.db.close)
        self.assertEqual(desktop.attach()["id"], 0)


    def test_reading_cache_keeps_anchor_and_ratio_together(self):
        self.cache.incoming(dict(event="history", project=0, active=4, turns=[], anchor="old"))
        self.cache.outgoing(dict(op="bookmark", id=4, offset=470, anchor="8/3", ratio=0.4))
        self.cache.outgoing(dict(op="bookmark", id=3, offset=1))
        pipe = io.BytesIO()
        self.cache.offline(pipe, 0, 4)
        row = json.loads(pipe.getvalue().splitlines()[0])
        self.assertEqual((row["bookmark"], row["anchor"], row["ratio"]), (470, "8/3", 0.4))
