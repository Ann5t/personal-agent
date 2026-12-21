"""Desktop installers in temporary user profiles, with inert test payloads."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import unittest


VERSION = Path(__file__).with_name("preview-version").read_text("ascii").strip()
LINUX_ID = "io.github.ann5t.personalagent.chat"


@unittest.skipUnless(os.name == "nt" and shutil.which("pwsh"), "requires Windows PowerShell 7")
class WindowsInstallChat(unittest.TestCase):
    def test_default_and_custom_installs_do_not_replace_other_versions(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            script = home / "install-chat.ps1"
            shutil.copyfile(Path(__file__).with_name(script.name), script)
            (home / "PersonalAgent.exe").write_bytes(b"new")
            version = home / "preview-version"
            version.write_text(VERSION)
            programs = home / "Programs"
            old = programs / "PersonalAgentPreview"
            old.mkdir(parents=True)
            records = []
            for name in ("PersonalAgent.exe", "PersonalAgent.previous.exe"):
                content = name.encode()
                (old / name).write_bytes(content)
                records.append(f"{hashlib.sha256(content).hexdigest()}  {name}\n")
            (old / ".pa-installed").write_text("".join(records))
            before = {p: p.read_bytes() for p in old.iterdir()}

            def install(*args, fail=False):
                result = subprocess.run(
                    ["pwsh", "-NoProfile", "-NonInteractive", "-File", script, "-NoShortcut", *args],
                    env=dict(os.environ, LOCALAPPDATA=tmp), capture_output=True, timeout=15)
                self.assertEqual(result.returncode != 0, fail, result.stderr)

            install()
            current = programs / ("PersonalAgentPreview-" + VERSION)
            self.assertEqual((current / "PersonalAgent.exe").read_bytes(), b"new")
            install("-Destination", old, fail=True)
            custom = home / "自选目录"
            install("-Destination", custom)
            version.write_text(VERSION + "1")
            (home / "PersonalAgent.exe").write_bytes(b"next")
            install("-Destination", custom, fail=True)
            install("-Destination", custom, "-Uninstall", fail=True)
            self.assertEqual((custom / "PersonalAgent.exe").read_bytes(), b"new")
            version.write_text(VERSION)
            install("-Destination", custom, "-Uninstall")
            install("-Uninstall")
            self.assertFalse(current.exists() or custom.exists())
            self.assertEqual({p: p.read_bytes() for p in old.iterdir()}, before)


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
        (self.dist / "preview-version").write_text(VERSION + "\n")
        ident = LINUX_ID + ".v" + VERSION.replace(".", "_").replace("-", "_")
        self.base = self.data / ident
        self.app = self.base / self.payload.name
        self.menu = self.data / "applications" / (ident + ".desktop")
        self.env = dict(HOME=str(self.home), XDG_DATA_HOME=str(self.data),
                        XDG_RUNTIME_DIR=str(self.home), PATH=os.environ["PATH"], LANG="C.UTF-8")

    def install(self, *args, fail=False):
        result = subprocess.run(["sh", self.script, *args], env=self.env,
                                capture_output=True, text=True, timeout=10)
        self.assertEqual(result.returncode != 0, fail, result.stderr)

    def test_old_install_and_previous_file_survive_uninstall_and_reinstall(self):
        old = self.data / LINUX_ID
        old.mkdir(parents=True)
        old_menu = self.data / "applications" / (LINUX_ID + ".desktop")
        old_menu.parent.mkdir()
        old_menu.write_text(f"X-PersonalAgent={LINUX_ID}\n")
        (old / ".owned").write_text(LINUX_ID + "\n")
        (old / "previous").write_bytes(b"original previous")
        (old / self.app.name).write_bytes(b"old client")
        before = {p: p.read_bytes() for p in [*old.iterdir(), old_menu]}
        for name in ("LICENSE", "COPYING", "THIRD-PARTY.txt"):
            (self.dist / name).write_text(name)
        self.install()
        menu = self.menu.read_text()
        self.assertIn("Name=Personal Agent Preview " + VERSION, menu)
        self.assertIn("Icon=" + str(self.base / "app.svg"), menu)
        self.assertIn("StartupWMClass=personal-agent-slint", menu)
        previous = self.base / "previous"
        note = self.base / "preview-licenses" / "note"
        previous.write_bytes(b"unmanaged")
        note.write_bytes(b"keep")
        self.install("--uninstall")
        self.assertFalse(self.menu.exists() or self.app.exists())
        self.app.write_bytes(b"my file")
        self.install(fail=True)
        self.install("--uninstall", fail=True)
        self.assertEqual(self.app.read_bytes(), b"my file")
        self.app.unlink()
        self.install()
        self.assertEqual(self.app.read_text(), self.first)
        self.assertEqual(previous.read_bytes(), b"unmanaged")
        self.assertEqual(note.read_bytes(), b"keep")
        self.assertEqual({p: p.read_bytes() for p in [*old.iterdir(), old_menu]}, before)

    def test_replacement_keeps_only_current_binary_and_leaves_user_files_alone(self):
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
        self.assertFalse((self.base / "previous").exists())
        self.install("--rollback", fail=True)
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
