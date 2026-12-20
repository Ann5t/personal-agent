"""Engineering adapters must stay inert until selected and approved."""
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

import bench_job as job


class BenchChecks(unittest.TestCase):
    def setUp(self):
        # These examples stub discovery, not distribution binaries or host serial devices.
        metadata = patch.object(job, "observations", return_value=[])
        metadata.start()
        self.addCleanup(metadata.stop)

    def test_disabled_or_unknown_tools_cannot_run(self):
        with patch.object(job, "ENABLED", set()), patch.object(job, "simulate") as sim:
            self.assertEqual(job.probe(False), {})
            with self.assertRaises(ValueError):
                job.execute({"tool": "ngspice", "program": "a"})
            sim.assert_not_called()
        with self.assertRaises(ValueError):
            job.command("shell", Path("source"))

    def test_input_has_a_size_limit_and_does_not_become_a_shell_argument(self):
        for invalid in ("", "\0", "测" * 22000, 1):
            with self.assertRaises(ValueError):
                job.simulate("ngspice", invalid, 1)
        with tempfile.TemporaryDirectory() as temp, patch.object(job, "ARCH", "x86_64"), \
                patch.object(job, "ROOT", Path(temp)), patch.object(job.os, "access", return_value=True):
            source = Path(temp) / "source"
            source.write_text("user circuit", encoding="ascii")
            tools = Path(temp) / "usr/bin"
            tools.mkdir(parents=True)
            for tool, packages in job.TOOLS.items():
                for name in packages:
                    (tools / name).touch()
                argv = job.command(tool, source)
                self.assertEqual(argv[0], "/usr/bin/bwrap")
                self.assertIn("--unshare-all", argv)
                self.assertIn("--disable-userns", argv)
                self.assertIn("--clearenv", argv)
                self.assertNotIn("user circuit", " ".join(argv))
                self.assertNotIn("/home", argv)
                self.assertNotIn("--dev-bind", argv)
                self.assertEqual(argv[argv.index(str(source)) - 1], "--ro-bind")

    def test_simulator_must_pass_its_reference_problem_to_be_listed(self):
        with patch.object(job, "ENABLED", {"iverilog"}), patch.object(job, "simulate") as sim, \
                patch.object(job, "fingerprint", return_value="a" * 64), \
                patch.object(job, "version", return_value=" 13.0"):
            sim.return_value = "wrong"
            self.assertEqual(job.probe(False), {})
            sim.return_value = "RESULT=42"
            snapshot = job.probe(False)
            self.assertEqual(set(snapshot), {"iverilog"})
            self.assertIn("13.0 · aaaaaaaaaaaa", snapshot["iverilog"]["label"])
            self.assertEqual(job.execute({"tool": "iverilog", "program": "code",
                                          "proof": snapshot["iverilog"]["proof"]}), "RESULT=42")

    def test_changed_binary_or_missing_proof_cannot_inherit_approval(self):
        with patch.object(job, "ENABLED", {"ngspice"}), patch.object(job, "simulate") as sim, \
                patch.object(job, "fingerprint", return_value="new"):
            for proof in (None, "wrong"):
                with self.assertRaises((ValueError, OSError)):
                    job.execute({"tool": "ngspice", "program": "example", "proof": proof})
            sim.assert_not_called()

    def test_serial_is_never_opened_by_discovery_or_after_a_device_change(self):
        with patch.object(job, "ENABLED", {"serial"}), \
                patch.object(job, "port_identity", return_value=("unused", 9600, None, "new")), \
                patch.dict(os.environ, PA_BOARD_LABEL="测量板"), patch.object(job.os, "open") as opened:
            info = job.probe(False)["serial"]
            self.assertIn("9600", info["label"])
            with self.assertRaises(ValueError):
                job.execute({"tool": "serial", "proof": "old"})
            opened.assert_not_called()

    def test_serial_refuses_any_host_path_or_rate_not_selected_by_admin(self):
        for path, speed in (("", "9600"), ("/dev/ttyUSB0", "9600"),
                            ("/tmp/port", "115200"), ("/dev/serial/by-id/example", "0")):
            with patch.dict(os.environ, PA_BOARD=path, PA_BOARD_BAUD=speed), \
                    self.assertRaises(ValueError):
                job.port_identity()

    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux tty")
    def test_approved_port_is_read_only_and_checked_after_open(self):
        entry = Mock(st_dev=1, st_ino=2, st_rdev=3, st_ctime_ns=4)
        with patch.object(job, "port_identity", return_value=("fake", 9600, entry, "id")), \
                patch.object(os, "open", return_value=42) as opened, patch.object(os, "close") as close, \
                patch.object(os, "fstat", return_value=entry) as stat, patch.object(job, "capture") as read:
            job.serial_read("id")
            flags = opened.call_args[0][1]
            self.assertEqual(flags & os.O_ACCMODE, os.O_RDONLY)
            self.assertTrue(flags & os.O_NOFOLLOW)
            read.assert_called_once_with(42, 9600, 5)
            stat.return_value = Mock(st_dev=1, st_ino=3, st_rdev=4)
            with self.assertRaises(ValueError):
                job.serial_read("id")
            self.assertEqual(read.call_count, 1)
            self.assertEqual(close.call_count, 2)

    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux PTY")
    def test_cancelling_a_real_read_loop_restores_terminal(self):
        import pty
        import subprocess
        import termios
        import time
        master, slave = pty.openpty()
        try:
            old = termios.tcgetattr(slave)
            # Use the packaged --run signal handler and a private PTY in
            # place of the physical-board resolver.
            code = ("import sys,bench_job as b; b.ENABLED={'serial'};"
                    f"b.serial_read=lambda proof:b.capture({slave},9600,5);"
                    "sys.argv=['bench_job.py','--run'];sys.exit(b.main())")
            with subprocess.Popen([sys.executable, "-B", "-c", code],
                                  cwd=Path(job.__file__).parent, pass_fds=(slave,),
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
                try:
                    child.stdin.write(b'{"tool":"serial","proof":"example"}')
                    child.stdin.close()
                    end = time.monotonic() + 3
                    while termios.tcgetattr(slave) == old and time.monotonic() < end:
                        time.sleep(.01)
                    self.assertNotEqual(termios.tcgetattr(slave), old)
                    child.terminate()
                    self.assertEqual(child.wait(timeout=1), 1)
                    self.assertEqual(termios.tcgetattr(slave), old)
                finally:
                    if child.poll() is None:
                        child.kill()
        finally:
            os.close(master)
            os.close(slave)

    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux PTY")
    def test_capture_limits_complete_lines_and_restores_terminal_even_on_failure(self):
        import pty
        import termios
        import tty
        for data in (b"value\n" * 36, b"partial", b"invalid\x00text\n", b"line\r\npartial"):
            master, slave = pty.openpty()
            try:
                tty.setraw(slave)
                old = termios.tcgetattr(slave)
                os.write(master, data)
                if data.startswith(b"value"):
                    self.assertEqual(job.capture(slave, 19200, .1).splitlines(), ["value"] * 32)
                elif data.startswith(b"line"):
                    self.assertEqual(job.capture(slave, 19200, .1), "line")
                else:
                    with self.assertRaises(ValueError):
                        job.capture(slave, 19200, .1)
                self.assertEqual(termios.tcgetattr(slave), old)
            finally:
                os.close(master)
                os.close(slave)


if __name__ == "__main__":
    unittest.main()
