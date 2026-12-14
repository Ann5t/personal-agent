"""Check real visual answers across a topic change and a restart.

Use a loopback server with one real vision model and synthetic test data only.
No key, downloaded user file, public address or external search service is needed.
"""
from __future__ import annotations

import argparse
import base64
from contextlib import ExitStack
from pathlib import Path
import runpy
import struct
from tempfile import TemporaryDirectory
import uuid
import zlib

from test_device import Device, wait


def swatches(right: bytes) -> bytes:
    """Lossless RGB test pattern. No filename, EXIF or caption encodes the answer."""
    def chunk(tag, data):
        return (struct.pack(">I", len(data)) + tag + data +
                struct.pack(">I", zlib.crc32(tag + data)))

    white = b"\xff\xff\xff"
    blank = b"\0" + white * 512
    row = b"\0" + (white * 32 + b"\xff\x00\x00" * 192 +
                     white * 64 + right * 192 + white * 32)
    return (b"\x89PNG\r\n\x1a\n" +
            chunk(b"IHDR", struct.pack(">IIBBBBB", 512, 256, 8, 2, 0, 0, 0)) +
            chunk(b"IDAT", zlib.compress(blank * 32 + row * 192 + blank * 32)) +
            chunk(b"IEND", b""))


def file(name: str, mime: str, content: bytes, **kwargs):
    return dict(name=name, mime=mime, data=base64.b64encode(content).decode(), **kwargs)


def exercise(host: Device, phone: Device, port: int, api: str):
    host.manage("host", name="本地验收", ip="127.0.0.1")
    phone.pair(host, "另一台设备")
    service = dict(name="本机视觉", api=api, endpoint=f"http://127.0.0.1:{port}/v1", models=[])
    models = host.api("discover", input=dict(service=service))
    assert len(models) == 1 and models[0].get("images"), ("missing image capability", models)
    host.api("configure", input=dict(service=dict(service, models=models)))
    choice = dict(host.api("overview")["defaults"], web="off")
    book = runpy.run_path(str(Path(__file__).with_name("verify-pages.py")))["book"]

    def ask(client: Device, text: str, files=()):
        sent = client.api("send", input=dict(
            space=project, text=text, request=str(uuid.uuid4()), uploads=list(files), choice=choice,
        ))
        def finished():
            return next((m for m in host.api("thread", id=project)["messages"]
                         if m["id"] == sent["answer"] and m["phase"] not in ("pending", "running")), None)
        answer = wait(finished, timeout=210)
        assert answer["phase"] == "complete", answer["details"].get("error")
        cites = answer["details"]["citations"]
        assert all(c["id"] != distractor["id"] for c in cites), "Unrelated notes selected"
        print(text, repr(answer["body"][:120]), [c["title"] for c in cites], flush=True)
        return answer["body"].casefold(), [c["id"] for c in cites]

    for color, expected in [(b"\x00\x00\xff", ("蓝", "blue")), (b"\x00\xdd\x00", ("绿", "green"))]:
        project = host.api("create", kind="project", title="颜色测量")["id"]
        pdf = file("照片颜色讲义.pdf", "application/pdf", book(2), shared=True,
                   pages=["练习题，右侧的颜色是紫色。", "左侧颜色为白色。"])
        distractor = host.api("upload", space=project, files=[pdf])[0]
        photo = file("现场.png", "image/png", swatches(color), shared=False)
        reply, cited = ask(phone, "左边的方块是什么颜色？只回答一种颜色。", [photo])
        assert len(cited) == 1 and ("红" in reply or "red" in reply)
        assert not any(c in reply for c in expected), "First answer disclosed the next answer"
        _, intervening = ask(host, "二加三等于几？只回答数字。")
        assert not intervening
        phone.stop()
        phone.start()
        reply, second = ask(phone, "我前面传的照片里，右边的方块是什么颜色？只回答一种颜色。")
        assert second == cited
        assert any(c in reply for c in expected), (expected, reply)
    print("PASS two different anonymous images, changed topic, restarted phone, actual visual answers")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("executable", type=Path)
    parser.add_argument("--port", type=int, required=True, choices=range(1, 65536), metavar="PORT")
    parser.add_argument("--api", choices=["chat", "responses"], default="chat")
    args = parser.parse_args()
    with TemporaryDirectory() as tmp, ExitStack() as stack:
        devices = [Device(Path(tmp) / name, args.executable) for name in ("host", "phone")]
        for machine in devices:
            stack.callback(machine.stop)
            machine.start()
        exercise(*devices, args.port, args.api)
