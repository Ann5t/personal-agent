"""Linux adapters for a disposable, headless, user-authorized window.

Never reuse the caller's DISPLAY, network namespace, cookies or home directory.
The launch prefix, application and mounted paths come exclusively from this host.
"""
import os
from pathlib import Path
import platform
import sys

ARCH = {"x86_64": "x86_64", "aarch64": "aarch64"}.get(platform.machine())
BASE = Path(os.environ.get("PA_WINDOW_TOOLS", "/")).resolve()


def binary(name):
    for root in (BASE, Path("/")):
        tool = root / "usr/bin" / name
        if tool.is_file() and os.access(tool, os.X_OK):
            return str(tool)
    raise FileNotFoundError(name)


def isolate():
    if not ARCH or not sys.platform.startswith("linux"):
        raise OSError("Linux required")
    lib = f"/usr/lib/{ARCH}-linux-gnu"
    cmd = ["/usr/bin/bwrap", "--die-with-parent", "--new-session", "--unshare-all",
           "--unshare-user", "--unshare-pid", "--unshare-net", "--cap-drop", "ALL",
           "--uid", "65534", "--gid", "65534", "--clearenv",
           "--setenv", "LANG", "C.UTF-8", "--setenv", "PATH", "/usr/bin",
           "--setenv", "HOME", "/tmp", "--setenv", "XDG_CACHE_HOME", "/tmp",
           "--ro-bind", lib, lib, "--symlink", "usr/lib", "/lib",
           "--proc", "/proc", "--dev", "/dev", "--size", "268435456", "--tmpfs", "/dev/shm",
           "--size", "268435456", "--tmpfs", "/tmp", "--chdir", "/tmp"]
    if ARCH == "x86_64":
        cmd += ["--ro-bind", "/usr/lib64", "/usr/lib64", "--symlink", "usr/lib64", "/lib64"]
    for path in ("/usr/share/fonts", "/usr/share/fontconfig", "/etc/fonts", "/var/cache/fontconfig"):
        if Path(path).is_dir():
            cmd += ["--ro-bind", path, path]
    # Optional administrator-prepared distribution packages. No path in the
    # client protocol can add a mount, set a command or select an executable.
    if BASE != Path("/") and (BASE / lib[1:]).is_dir():
        cmd += ["--ro-bind", str(BASE / lib[1:]), "/packages",
                "--setenv", "LD_LIBRARY_PATH", "/packages"]
    font = Path(__file__).resolve().with_name("NotoSansSC.ttf")
    if font.is_file():
        cmd += ["--ro-bind", str(font), "/tmp/.local/share/fonts/NotoSansSC.ttf"]
    return cmd


def browser_command():
    chromium = Path(os.environ.get("PA_CHROMIUM", "/usr/lib/chromium/chromium")).resolve(strict=True)
    if (not chromium.is_file() or not os.access(chromium, os.X_OK)
            or chromium.name not in ("chrome-headless-shell", "headless_shell", "chrome", "chromium")
            or chromium.parent in (Path("/"), Path("/usr/bin"), Path.home())):
        raise ValueError("Select an unpacked Chromium distribution")
    # Never bind a whole download directory or user profile. Keep Chromium's
    # own renderer sandbox and CDP pipes. No debug port.
    cmd = isolate()
    root = chromium.parent
    files = (chromium.name, "icudtl.dat", "resources.pak", "chrome_100_percent.pak",
             "chrome_200_percent.pak", "headless_command_resources.pak", "headless_lib_data.pak",
             "headless_lib_strings.pak", "v8_context_snapshot.bin", "snapshot_blob.bin",
             "libEGL.so", "libGLESv2.so", "libvk_swiftshader.so", "libvulkan.so.1",
             "vk_swiftshader_icd.json", "chrome_crashpad_handler")
    for name in files:
        path = root / name
        if path.is_file() and not path.is_symlink():
            cmd.extend(("--ro-bind", str(path), "/chromium/" + name))
    for name in ("zh-CN", "en-US"):
        pack = root / "locales" / (name + ".pak")
        if pack.is_file():
            cmd.extend(("--ro-bind", str(pack), "/chromium/locales/" + pack.name))
    return tuple(cmd + ["--remount-ro", "/", "/chromium/" + chromium.name])


def desktop_command(kind):
    if kind not in ("calc", "pad"):
        raise ValueError("Unsupported program")
    cmd = isolate() + ["--disable-userns", "--assert-userns-disabled",
                       "--setenv", "DISPLAY", ":91", "--ro-bind", "/bin/sh", "/bin/sh"]
    python = Path("/usr/bin/python3").resolve(strict=True)
    std = "/usr/lib/" + python.name
    cmd += ["--ro-bind", str(python), "/usr/bin/python3", "--ro-bind", std, std]
    for name in ("Xvfb", "xkbcomp", "xdotool"):
        cmd += ["--ro-bind", binary(name), "/usr/bin/" + name]
    cmd += ["--ro-bind", "/usr/share/X11", "/usr/share/X11"]
    for path in ("/usr/share/xkeyboard-config-2", "/usr/share/xkeyboard-config"):
        if Path(path).is_dir():
            cmd += ["--ro-bind", path, path]
    if kind == "calc":
        cmd += ["--ro-bind", binary("xcalc"), "/usr/bin/xcalc"]
        for root in (BASE, Path("/")):
            path = root / "etc/X11/app-defaults"
            if (path / "XCalc").is_file():
                cmd += ["--ro-bind", str(path), "/etc/X11/app-defaults",
                        "--setenv", "XAPPLRESDIR", "/etc/X11/app-defaults"]
                break
    else:
        for root in (BASE, Path("/")):
            path = root / "usr/share/tcltk"
            if path.is_dir():
                cmd += ["--ro-bind", str(path), "/usr/share/tcltk"]
                break
        if BASE != Path("/") and (BASE / std[1:] / "tkinter").is_dir():
            cmd += ["--ro-bind", str(BASE / std[1:]), "/tk"]
    return cmd + ["--ro-bind", str(Path(__file__).resolve()), "/desktop.py",
                  "--remount-ro", "/", "/usr/bin/python3", "-IB", "/desktop.py", kind]


def screenshot(width, height):
    """Read a fixed 24-bit Xvfb framebuffer, never the user's display."""
    import base64
    import struct
    import zlib

    def chunk(name, data):
        return struct.pack(">I", len(data)) + name + data + struct.pack(">I", zlib.crc32(name + data))

    with open("/tmp/Xvfb_screen0", "rb") as frame:
        info = struct.unpack(">25I", frame.read(100))
        if (info[1:6] != (7, 2, 24, width, height) or info[7] != 0 or info[11] != 32
                or info[12] != width * 4 or info[14:17] != (0xff0000, 0xff00, 0xff)):
            raise ValueError("Unsupported framebuffer")
        frame.seek(info[0] + info[19] * 12)
        bgra = frame.read(width * height * 4)
    if len(bgra) != width * height * 4:
        raise OSError("Incomplete frame")
    raw = bytearray(width * height * 3)
    raw[0::3], raw[1::3], raw[2::3] = bgra[2::4], bgra[1::4], bgra[::4]
    lines = b"".join(b"\0" + raw[i:i+3*width] for i in range(0, len(raw), 3*width))
    png = (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
           + chunk(b"IDAT", zlib.compress(lines, 2)) + chunk(b"IEND", b""))
    return dict(width=width, height=height, image=base64.b64encode(png).decode())


def desktop(kind):
    import json
    import subprocess as sp
    import time

    def start(*args):
        return sp.Popen(args, stdin=sp.DEVNULL, stdout=sp.DEVNULL)

    def xdo(*args):
        return sp.check_output(["xdotool", *map(str, args)], timeout=2).decode().strip()

    width, height = (600, 480) if kind == "calc" else (800, 600)
    Path("/tmp/.X11-unix").mkdir(mode=0o700)
    screen = start("Xvfb", ":91", "-nolisten", "tcp", "-noreset", "-screen", "0",
                   f"{width}x{height}x24", "-fbdir", "/tmp")
    for _ in range(120):
        if Path("/tmp/.X11-unix/X91").exists():
            break
        if screen.poll() is not None:
            raise OSError("Xvfb could not start")
        time.sleep(.025)
    time.sleep(.12)
    if kind == "calc":
        app = start("xcalc", "-title", "Workpad", "-geometry", f"{width}x{height}+0+0")
    else:
        app = start("/usr/bin/python3", "-IB", "/desktop.py", "editor", str(width), str(height))
    win = xdo("search", "--sync", "--onlyvisible", "--name", "^Workpad$").splitlines()[-1]
    xdo("windowfocus", "--sync", win)
    time.sleep(.13)
    keys = {"Enter": "Return", "Backspace": "BackSpace", "Escape": "Escape", "Tab": "Tab",
            "ArrowLeft": "Left", "ArrowRight": "Right", "ArrowUp": "Up", "ArrowDown": "Down",
            "SelectAll": "ctrl+a", "Undo":"ctrl+z"}
    for line in sys.stdin:
        req = json.loads(line)
        op = req["action"]
        if op == "end":
            break
        if screen.poll() is not None or app.poll() is not None:
            raise OSError("Window closed")
        if op in ("tap", "scroll"):
            x, y = req["x"], req["y"]
            if not 0 <= x < width or not 0 <= y < height:
                raise ValueError("Outside screen")
            xdo("mousemove", x, y, "click", "1" if op == "tap" else "5" if req["dy"] > 0 else "4")
        elif op == "key":
            xdo("key", "--clearmodifiers", keys[req["key"]])
        elif op == "text":
            value = req["value"]
            if kind == "calc":
                if not value or not all(c in "0123456789.+-*/=()" for c in value):
                    raise ValueError("Numbers and operators only")
                xdo("type", "--delay", "12", "--", value)
            else:
                Path("/tmp/paste").write_text(value, encoding="utf-8")
                xdo("key", "F8")
        elif op not in ("watch", "start", "extract"):
            raise ValueError("Unknown action")
        if op != "watch":
            time.sleep(.10)
        result = screenshot(width, height)
        if op == "extract" and kind == "pad":
            result["body"] = Path("/tmp/note").read_text(encoding="utf-8")
        print(json.dumps(result, separators=(",", ":")), flush=True)


def editor(w, h):
    if Path("/tk").is_dir():
        sys.path[0:0] = ["/tk", "/tk/lib-dynload"]
    import tkinter as tk
    window = tk.Tk()
    window.title("Workpad")
    window.overrideredirect(True)
    window.geometry(f"{w}x{h}+0+0")
    window.configure(bg="#fafbf9")
    bar = tk.Frame(window, bg="#edf2ef", padx=18, pady=12)
    bar.pack(fill="x")
    tk.Label(bar, text="临时文稿", bg="#edf2ef", fg="#185e51",
             font=("sans", 14, "bold")).pack(side="left")
    count = tk.Label(bar, bg="#edf2ef", fg="#4b655e", font=("sans", 12))
    count.pack(side="right")
    pad = tk.Text(window, font=("sans", 14), wrap="word", bg="#fafbf9", fg="#1f2726",
                  bd=0, padx=22, pady=20, spacing3=5, undo=True, insertofftime=0, highlightthickness=0)
    pad.pack(fill="both", expand=True)

    def save(*_):
        value = pad.get("1.0", "end-1c")
        Path("/tmp/note").write_text(value, encoding="utf-8")
        count.configure(text=f"{len(value)} 字")
        pad.edit_modified(False)

    def paste(_):
        path = Path("/tmp/paste")
        if path.is_file():
            if pad.tag_ranges(tk.SEL):
                pad.delete("sel.first", "sel.last")
            pad.insert("insert", path.read_text(encoding="utf-8"))
            pad.see("insert")
            path.unlink()
        return "break"

    pad.bind("<F8>", paste)
    pad.bind("<Control-a>", lambda _: (pad.tag_add("sel", "1.0", "end-1c"), "break")[1])
    pad.bind("<<Modified>>", lambda _: save() if pad.edit_modified() else None)
    save()
    pad.focus_force()
    window.mainloop()


if __name__ == "__main__":
    if sys.argv[1] == "editor":
        editor(*map(int, sys.argv[2:]))
    else:
        desktop(sys.argv[1])
