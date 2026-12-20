"""Fixed Linux adapters for one explicitly approved engineering trial.

The server chooses a tool by ID. A source file never becomes a shell argument.
No host project, home, installer, device, DISPLAY or network enters a simulation.
"""
from pathlib import Path
import hashlib
import json
import os
import platform
import re
import stat
import subprocess as sp
import sys
import tempfile
import time

ROOT = Path(os.environ.get("PA_BENCH_ROOT", "/")).resolve()
ENABLED = frozenset(os.environ.get("PA_BENCH", "").split(","))
ARCH = platform.machine()
LABELS = {"ngspice": "ngspice", "iverilog": "Icarus Verilog", "avr": "AVR GCC + simavr"}
TOOLS = {"ngspice": ("ngspice",), "iverilog": ("iverilog", "vvp"),
         "avr": ("avr-gcc", "avr-objcopy", "avr-size", "simavr")}
TESTS = {
    "ngspice": ("Voltage divider\nV1 in 0 5\nR1 in out 1k\nR2 out 0 1k\n.op\n.end\n", "2.500000"),
    "iverilog": ('module top; initial begin $display("RESULT=%0d",6*7); $finish; end endmodule', "RESULT=42"),
    "avr": ("""#include <avr/io.h>
#include <avr/sleep.h>
int main(void) {
    UBRR0 = 103;
    UCSR0B = (1 << TXEN0);
    for (const char *p = "OK\\n"; *p; ++p) {
        while (!(UCSR0A & (1 << UDRE0))) { }
        UDR0 = *p;
    }
    while (!(UCSR0A & (1 << TXC0))) { }
    sleep_enable();
    sleep_cpu();
}
""", "OK"),
}


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def fixed(path):
    """Resolve only host-defined distribution files, never a request path."""
    src = ROOT / path.lstrip("/")
    return src if src.exists() else Path(path)


def command(tool, source):
    require(tool in TOOLS and ARCH in ("x86_64", "aarch64"), "该主机不支持此工具")
    lib = "/usr/lib/" + ARCH + "-linux-gnu"
    cmd = ["/usr/bin/bwrap", "--new-session", "--die-with-parent", "--unshare-all",
           "--unshare-user", "--unshare-pid", "--unshare-net", "--disable-userns",
           "--assert-userns-disabled", "--uid", "65534", "--gid", "65534", "--cap-drop", "ALL",
           "--clearenv", "--setenv", "HOME", "/tmp", "--setenv", "TMPDIR", "/tmp",
           "--setenv", "LANG", "C.UTF-8", "--setenv", "PATH", "/usr/bin",
           "--ro-bind", lib, lib, "--symlink", "usr/lib", "/lib",
           "--dev", "/dev", "--proc", "/proc", "--size", "134217728", "--tmpfs", "/tmp",
           "--chdir", "/tmp", "--ro-bind", str(source), "/source"]
    if ARCH == "x86_64":
        cmd += ["--ro-bind", "/usr/lib64", "/usr/lib64", "--symlink", "usr/lib64", "/lib64"]
    if ROOT != Path("/") and (ROOT / lib[1:]).is_dir():
        cmd += ["--ro-bind", str(ROOT / lib[1:]), "/packages",
                "--setenv", "LD_LIBRARY_PATH", "/packages"]
    for name in TOOLS[tool]:
        dst = "/usr/bin/" + name
        path = fixed(dst)
        require(path.is_file() and os.access(path, os.X_OK), "缺少工具 " + name)
        cmd += ["--ro-bind", str(path), dst]
    if tool == "ngspice":
        # Batch mode only. No shell, plug-ins from the host environment, or init files.
        init = source.with_name("spinit")
        init.write_text("* isolated batch\n", encoding="ascii")
        init.chmod(0o444)
        cmd += ["--setenv", "SPICE_SCRIPTS", "/conf", "--ro-bind", str(init), "/conf/spinit"]
        args = ["/usr/bin/ngspice", "-n", "-b", "/source"]
    else:
        cmd += ["--ro-bind", "/bin/sh", "/bin/sh"]
        if tool == "iverilog":
            ivl = lib + "/ivl"
            path = fixed(ivl) if fixed(ivl).is_dir() else fixed("/usr/lib/ivl")
            cmd += ["--ro-bind", str(path), "/ivl"]
            args = ["/bin/sh", "-ec", "iverilog -B /ivl -g2012 -o /tmp/design /source\nexec vvp -M /ivl -n /tmp/design"]
        else:
            for path in ("/usr/lib/avr", "/usr/lib/gcc/avr"):
                cmd += ["--ro-bind", str(fixed(path)), path]
            args = ["/bin/sh", "-ec",
                    "avr-gcc -Os -mmcu=atmega328p -DF_CPU=16000000UL -std=gnu11 -Wall -x c /source -o app.elf\n"
                    "avr-size app.elf\n"
                    "avr-objcopy -O ihex -R .eeprom app.elf app.hex\n"
                    "exec simavr -m atmega328p -f 16000000 app.hex"]
    return cmd + ["--remount-ro", "/", *args]


def limits():
    import resource
    for which, value in [(resource.RLIMIT_CORE, 0), (resource.RLIMIT_AS, 768 << 20),
                         (resource.RLIMIT_CPU, 22), (resource.RLIMIT_NPROC, 64),
                         (resource.RLIMIT_FSIZE, 4 << 20), (resource.RLIMIT_NOFILE, 128)]:
        limit = resource.getrlimit(which)[1]
        if limit != resource.RLIM_INFINITY:
            value = min(value, limit)
        resource.setrlimit(which, (value, value))


def clean(data):
    s = re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "", data.decode("utf-8", "replace"))
    return "".join(c for c in s if c.isprintable() or c in "\t\n")


def observations(tool):
    """Process-local liveness checks. These paths are never advertised to paired clients."""
    paths = [Path(__file__)]
    if tool in TOOLS:
        paths += [fixed("/usr/bin/" + name) for name in TOOLS[tool]]
    elif tool == "serial":
        paths.append(Path(os.environ["PA_BOARD"]))
    files = []
    for path in paths:
        meta = path.stat()
        files.append([str(path.absolute()), meta.st_dev, meta.st_ino, meta.st_size, meta.st_mtime_ns])
    return files


def fingerprint(tool):
    """Bind a trial to the executables that passed the startup example."""
    require(tool in TOOLS, "未知仿真工具")
    proof = hashlib.sha256(tool.encode("ascii"))
    for name in TOOLS[tool]:
        path = fixed("/usr/bin/" + name)
        require(path.is_file() and os.access(path, os.X_OK), "缺少工具 " + name)
        single = hashlib.sha256()
        with path.open("rb") as file:
            for block in iter(lambda: file.read(256 * 1024), b""):
                single.update(block)
        proof.update(single.digest())
    return proof.hexdigest()


def version(tool):
    # Run fixed version queries in the same sandbox, even for non-system installations.
    with tempfile.TemporaryDirectory() as folder, tempfile.TemporaryFile() as out:
        src = Path(folder) / "source"
        src.touch()
        cmd = command(tool, src)
        argv = cmd[:cmd.index("--remount-ro") + 2] + ["/usr/bin/" + TOOLS[tool][0],
            {"ngspice": "--version", "iverilog": "-V", "avr": "-dumpfullversion"}[tool]]
        result = sp.run(argv, stdin=sp.DEVNULL, stdout=out, stderr=sp.STDOUT,
                        preexec_fn=limits, env={}, timeout=5)
        out.seek(0)
        result_text = clean(out.read(4096))
    if not result.returncode:
        match = re.search({"ngspice": r"ngspice[- ]([0-9.]+)", "iverilog": r"version ([0-9.]+)",
                           "avr": r"^([0-9.]+)"}[tool], result_text, re.I)
        if match:
            return " " + match[1][:20]
    # The build fingerprint still distinguishes tools without a parseable version.
    return ""


def simulate(tool, body, timeout):
    require(isinstance(body, str) and 0 < len(body.encode()) <= 65536 and "\0" not in body, "源码无效")
    with tempfile.TemporaryDirectory() as folder, tempfile.TemporaryFile() as out:
        src = Path(folder) / "source"
        src.write_bytes(body.encode())
        src.chmod(0o444)
        result = sp.run(command(tool, src), stdin=sp.DEVNULL, stdout=out, stderr=sp.STDOUT,
                        preexec_fn=limits, env={}, timeout=timeout)
        out.seek(0)
        data = out.read(512 * 1024 + 1)
    require(len(data) <= 512 * 1024, "输出超过 512 KiB。请缩小实验后再试")
    text = clean(data).strip()
    # Don't return launcher diagnostics containing private host paths.
    if "bwrap:" in text:
        raise ValueError("未能建立隔离环境，请在执行设备运行 pa tools-check")
    require(result.returncode == 0, text[:6000] or "工具执行失败")
    require(text, "工具没有输出，请检查输出语句")
    return text


RATES = (9600, 19200, 38400, 57600, 115200)
PORTS = Path("/dev/serial/by-id")


def port_identity():
    # Do not open any serial port while listing tools. Even an initial open
    # can reset an attached board. Require the host to choose a stable USB ID.
    rate = int(os.environ.get("PA_BOARD_BAUD", "9600"))
    ref = Path(os.environ.get("PA_BOARD", ""))
    require(rate in RATES and ref.parent == PORTS and ref.is_symlink(), "请配置稳定的 USB 串口和波特率")
    port = ref.resolve(strict=True)
    require(re.fullmatch(r"/dev/tty(?:USB|ACM)[0-9]+", str(port)), "仅支持 USB 串口")
    entry = port.stat()
    require(stat.S_ISCHR(entry.st_mode) and os.access(port, os.R_OK), "串口未接入或没有读取权限")
    stamp = f"{ref.name}:{entry.st_rdev}:{entry.st_ino}:{entry.st_ctime_ns}:{rate}"
    return port, rate, entry, hashlib.sha256(stamp.encode()).hexdigest()


def capture(fd, rate, seconds):
    import fcntl
    import select
    import termios
    fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    old = termios.tcgetattr(fd)
    try:
        # Set raw 8N1, turn off echo, do not flush or send a command.
        attrs = termios.tcgetattr(fd)
        attrs[0] = attrs[1] = attrs[3] = 0
        attrs[2] = termios.CS8 | termios.CLOCAL | termios.CREAD
        attrs[4] = attrs[5] = getattr(termios, "B" + str(rate))
        attrs[6][termios.VMIN] = 1
        attrs[6][termios.VTIME] = 0
        termios.tcsetattr(fd, termios.TCSANOW, attrs)
        deadline = time.monotonic() + seconds
        data = bytearray()
        while data.count(b"\n") < 32 and len(data) < 16384:
            left = deadline - time.monotonic()
            if left <= 0 or not select.select([fd], [], [], left)[0]:
                break
            chunk = os.read(fd, min(2048, 16384 - len(data)))
            require(chunk, "串口已断开，采集未确认。不会自动重试")
            data.extend(chunk)
        require(b"\n" in data, "没有收到完整的文本行，请核对设备和波特率")
        rows = data.split(b"\n")[:-1][:32]
        text = b"\n".join(rows).decode("utf-8")
        require(text.strip() and all(c.isprintable() or c in "\r\t\n" for c in text),
                "仅接收 UTF-8 文本行，请核对波特率和当前输出")
        return text.replace("\r\n", "\n").rstrip("\r")
    finally:
        termios.tcsetattr(fd, termios.TCSANOW, old)


def serial_read(proof):
    port, rate, stat1, actual = port_identity()
    require(actual == proof, "串口已变化，请重新核对")
    fd = os.open(port, os.O_RDONLY | os.O_NOCTTY | os.O_NONBLOCK | os.O_NOFOLLOW)
    try:
        stat2 = os.fstat(fd)
        require(os.path.samestat(stat1, stat2) and stat1.st_rdev == stat2.st_rdev
                and stat1.st_ctime_ns == stat2.st_ctime_ns, "串口已变化，请重新核对")
        return capture(fd, rate, 5)
    finally:
        os.close(fd)


def serial_demo():
    # Test the same receive loop with a fresh PTY, never a user terminal.
    import pty
    import threading
    import tty
    master, slave = pty.openpty()
    try:
        tty.setraw(slave)

        def send():
            time.sleep(.08)
            os.write(master, b"sample,value\n1,19.2\n2,19.6\n3,19.5\n")

        thread = threading.Thread(target=send)
        thread.start()
        try:
            return capture(slave, 9600, .45)
        finally:
            thread.join()
    finally:
        os.close(master)
        os.close(slave)


def probe(verbose):
    tools = {}
    for tool, label in {**LABELS, "serial-demo": "虚拟串口", "serial": "USB 串口"}.items():
        if not verbose and tool not in ENABLED:
            continue
        proof = ""
        try:
            if tool == "serial":
                _, rate, _, proof = port_identity()
                name = os.environ.get("PA_BOARD_LABEL", "").strip()
                require(0 < len(name) <= 32 and name.isprintable(), "请设置 PA_BOARD_LABEL 以区分设备")
                label = f"{name} · {rate} 8N1"
                note = "检测到端口，未打开"
            elif tool == "serial-demo":
                require("3,19.5" in serial_demo(), "串口示例结果不符")
                note = "示例通过"
            else:
                proof = fingerprint(tool)
                number = version(tool)
                label = (("AVR GCC" + number + " + simavr") if tool == "avr" else label + number)
                label += " · " + proof[:12]
                body, marker = TESTS[tool]
                text = simulate(tool, body, 10)
                require(marker in text, "示例结果不符")
                require(proof == fingerprint(tool), "自检过程中工具已变化")
                note = "示例通过"
            if tool in ENABLED:
                tools[tool] = {"label": label, "proof": proof, "files": observations(tool)}
            if verbose:
                print(tool, label, note, "已启用" if tool in ENABLED else "尚未启用", flush=True)
        except (ValueError, OSError, sp.SubprocessError) as e:
            if verbose:
                print(label, "未就绪", str(e)[:180], flush=True)
    return tools


def execute(req):
    tool = req["tool"]
    require(tool in ENABLED, "该工具尚未在执行设备上启用")
    if tool == "serial":
        return serial_read(req["proof"])
    if tool == "serial-demo":
        return serial_demo()
    require(req.get("proof") == fingerprint(tool), "仿真软件已变化，请重启执行端自检并重新确认实验")
    return simulate(tool, req["program"], 24)


def interrupted(signum, frame):
    # Let capture() restore tty attributes on cancellation and parent exit.
    raise InterruptedError("stopped")


def main():
    if sys.argv[1:] == ["--check"]:
        probe(True)
    elif sys.argv[1:] == ["--probe"]:
        print(json.dumps(probe(False)))
    elif sys.argv[1:] == ["--run"]:
        import signal
        signal.signal(signal.SIGTERM, interrupted)
        try:
            print(execute(json.loads(sys.stdin.buffer.read(500000))), end="")
        except ValueError as e:
            print(str(e)[:6000])
            return 1
        except (KeyError, OSError, sp.SubprocessError):
            print("无法确认工具输出。请检查设备、时限和隔离环境，未重新执行。")
            return 1
    else:
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
