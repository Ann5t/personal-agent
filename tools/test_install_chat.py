"""Linux desktop client installation. Only temporary XDG and home directories."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import unittest


@unittest.skipUnless(sys.platform.startswith("linux"), "requires Linux coreutils")
class InstallChat(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        self.data = self.home / '临时 文件 100% $USER'
        self.dist = self.home / "client package"
        self.dist.mkdir()
        self.script = self.dist / "install-chat.sh"
        shutil.copyfile(Path(__file__).with_name("install-chat.sh"), self.script)
        self.payload = self.dist / "personal-agent-slint"
        self.first = '#!/bin/sh\nprintf %s "$1" > "$HOME/opened"\n'
        self.payload.write_text(self.first)
        (self.dist / "app.svg").write_text("<svg/>")
        ident = "io.github.ann5t.personalagent.chat"
        self.base = self.data / ident
        self.app = self.base / self.payload.name
        self.menu = self.data / "applications" / (ident + ".desktop")
        self.env = dict(HOME=str(self.home), XDG_DATA_HOME=str(self.data),
                        XDG_RUNTIME_DIR=str(self.home), PATH=os.environ["PATH"], LANG="C.UTF-8")

    def install(self, *args, fail=False):
        result = subprocess.run(["sh", self.script, *args], env=self.env,
                                capture_output=True, text=True, timeout=10)
        self.assertEqual(result.returncode != 0, fail, result.stderr)

    def test_updates_preserve_previous_version_and_user_content(self):
        draft = self.home / "PersonalAgent/client/draft"
        draft.parent.mkdir(parents=True)
        legacy = self.data / "applications/io.github.ann5t.personalagent.desktop"
        legacy.parent.mkdir(parents=True)
        for path in (draft, legacy):
            path.write_text("keep")
        self.install()
        self.assertTrue(self.menu.is_file() and os.access(self.app, os.X_OK))
        self.install("--rollback", fail=True)
        self.payload.write_text("next")
        self.install()
        self.install()
        self.assertEqual(self.app.read_text(), "next")
        self.install("--rollback")
        self.assertEqual(self.app.read_text(), self.first)
        self.install("--rollback")
        self.assertEqual(self.app.read_text(), "next")
        more = self.base / "other"
        more.write_text("keep")
        self.script = self.base / self.script.name
        self.install("--uninstall")
        self.assertFalse(self.menu.exists() or self.app.exists())
        for path in (draft, legacy, more):
            self.assertEqual(path.read_text(), "keep")

    def test_unmanaged_files_and_links_are_never_replaced(self):
        self.base.mkdir(parents=True)
        self.app.write_text("keep")
        self.install(fail=True)
        self.install("--uninstall", fail=True)
        self.assertEqual(self.app.read_text(), "keep")
        self.app.unlink()
        self.base.rmdir()
        self.install()
        self.menu.write_text("another entry")
        self.payload.write_text("next")
        self.install(fail=True)
        self.install("--uninstall", fail=True)
        self.assertEqual(self.menu.read_text(), "another entry")
        self.assertEqual(self.app.read_text(), self.first)
        self.menu.unlink()
        self.menu.symlink_to(self.payload)
        self.install(fail=True)
        self.assertTrue(self.menu.is_symlink())
        self.assertEqual(self.payload.read_text(), "next")

    @unittest.skipUnless(shutil.which("gio"), "requires GLib's desktop launcher")
    def test_launch_from_menu_with_escaped_path_and_invitation(self):
        self.install()
        invite = self.home / "打开 100%.pa1"
        invite.touch()
        subprocess.run(["gio", "launch", self.menu, invite], env=self.env,
                       check=True, timeout=5)
        opened = self.home / "opened"
        for _ in range(100):
            if opened.exists() and opened.read_text() == str(invite):
                return
            time.sleep(0.02)
        self.fail("desktop menu did not launch the installed application with the file")
