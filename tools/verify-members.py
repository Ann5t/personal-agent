"""Exercise individual archive members and embedded Office media through actual tool calls."""

import contextlib
import io
import runpy
import struct
import tarfile
import zipfile
import zlib
from pathlib import Path
from test_device import Device


helper = runpy.run_path(str(Path(__file__).with_name("verify-assistant.py")))
ask, upload, replay = helper["ask"], helper["upload"], helper["replay"]


def picture():
    def part(k, data):
        return (
            struct.pack(">I", len(data))
            + k
            + data
            + struct.pack(">I", zlib.crc32(k + data))
        )

    return (
        b"\x89PNG\r\n\x1a\n"
        + part(b"IHDR", struct.pack(">IIBBBBB", 8, 6, 8, 2, 0, 0, 0))
        + part(b"IDAT", zlib.compress((b"\0" + b"\xf0\x10\x88" * 8) * 6))
        + part(b"IEND", b"")
    )


def check(file, mode, entry, start=0, length=60):
    return "read_archive", dict(
        file=file, mode=mode, entry=entry, start=start, length=length
    )


def run(root, exe, server):
    with contextlib.ExitStack() as stack:
        owner, peer = (Device(root / n, exe) for n in ["host", "phone"])
        for d in (owner, peer):
            stack.callback(d.stop)
            d.start()
        owner.manage("host", name="主设备", ip="127.0.0.1")
        peer.pair(owner, "手机")
        owner.api(
            "configure",
            input={
                "service": {
                    "name": "local",
                    "api": "deepseek",
                    "endpoint": f"http://127.0.0.1:{server.server_port}",
                    "models": [{"id": "test", "images": True}],
                },
                "key": "synthetic-key",
            },
        )
        choice = owner.api("overview")["defaults"]
        space = owner.api("create", kind="project", title="实验")["id"]
        f = io.BytesIO()
        with zipfile.ZipFile(f, "w", zipfile.ZIP_DEFLATED) as a:
            a.writestr(
                "dir/" * 18 + "inner.rs", b"q" * 820004 + "远处的文本890".encode()
            )
            a.writestr("../ignored", "never-show-g62")
            a.writestr("images/一.png", picture())
            a.writestr("sensor/out.dat", b"\x01\x88\xff\x00")
            for i in range(120):
                a.writestr(f"dir/sample-{i}.m", f"x={i};")
        owner.api("upload", space=space, files=[upload("图集.zip", f.getvalue())])

        def step(mode, entry, *args):
            return check("图集.zip", mode, entry, *args)

        msg = ask(
            peer,
            space,
            choice,
            "核对编号",
            server,
            [
                step("list", 0),
                step("list", 0, 61),
                step("text", 1, 820004),
                step("image", 3),
                step("hex", 4),
                step("text", 2),
            ],
        )
        assert msg["phase"] == "complete", msg
        calls = list(map(replay, server.calls))
        assert "inner.rs" in calls[1] and "sample-100.m" in calls[2]
        assert "远处的文本890" not in calls[2] and "远处的文本890" in calls[3]
        assert "data:image/jpeg;base64," in calls[4]
        assert "01 88 ff 00" in calls[5]
        assert "never-show-g62" not in calls[-1] and "ignored" not in calls[-1]
        assert not msg["details"]["activity"][-1]["success"]
        print(
            "PASS paged ZIP listing, deep text, embedded photo and binary, unsafe path rejected"
        )
        query = "远处的文本"
        msg = ask(
            peer,
            space,
            choice,
            "在图集.zip中查找记录",
            server,
            [("find_in_files", dict(file="图集.zip", query=query, offset=0))],
        )
        view = replay(server.calls[-1])
        assert (
            "entry=1" in view
            and "位置 820004" in view
            and query + "890" in view
            and "never-show-g62" not in view
        ), view[-900:]
        print("PASS archive search beyond first preview, matched member can be opened")
        f = io.BytesIO()
        with tarfile.open(fileobj=f, mode="w:gz") as a:
            data = "二号记录7789".encode("gbk")
            m = tarfile.TarInfo("./dataset/trial1.txt")
            m.size = len(data)
            a.addfile(m, io.BytesIO(data))
        owner.api("upload", space=space, files=[upload("archive.tar.gz", f.getvalue())])
        msg = ask(
            peer, space, choice, "继续读", server, [check("archive.tar.gz", "text", 1)]
        )
        assert "二号记录7789" in replay(server.calls[1])
        assert msg["details"]["activity"][-1]["success"]
        hits = owner.api(
            "inspect",
            id=next(
                d["id"]
                for d in owner.api("files", space=space)
                if d["name"] == "archive.tar.gz"
            ),
            version=1,
            input=dict(mode="find", start=0, query="7789"),
        )["hits"]
        assert (
            len(hits) == 1 and hits[0]["entry"]["id"] == 1 and hits[0]["offset"] == 12
        ), hits
        print("PASS compressed TAR member search, GBK")
        f = io.BytesIO()
        with zipfile.ZipFile(f, "w", zipfile.ZIP_DEFLATED) as z:
            z.writestr(
                "first.py",
                b" " * (1024 * 1024 - 7) + b"alpha789-abc\n" + b"mark-b77\n" * 25,
            )
            for n in range(216):
                z.writestr(f"dir{n}/main.txt", "晚安")
            z.writestr("last.R", "marker\nMark-B77")
        group = owner.api(
            "upload", space=space, files=[upload("sources.zip", f.getvalue())]
        )[0]

        def all_hits(needle):
            start, answers = 0, []
            while start is not None:
                got = owner.api(
                    "inspect",
                    id=group["id"],
                    version=1,
                    input=dict(mode="find", start=start, query=needle),
                )
                answers.extend(
                    (hit["entry"]["name"], hit["offset"]) for hit in got["hits"]
                )
                assert got["next"] is None or got["next"] > start
                start = got["next"]
            return answers

        assert all_hits("alpha789-abc") == [("first.py", 1024 * 1024 - 7)]
        expected = [("first.py", 1024 * 1024 + 6 + 9 * i) for i in range(25)] + [
            ("last.R", 7)
        ]
        got = all_hits("mark-b77")
        assert got == expected, got
        print(
            "PASS cross-window & paged archive search, no duplicated or skipped matches"
        )
        text = "常规记录\n" * 109003
        last = len(text.encode())
        token = "末尾测量值3791"
        for name, codec in [("早期.dat", "gb18030"), ("记录.txt", "utf-16")]:
            owner.api(
                "upload",
                space=space,
                files=[upload(name, (text + token).encode(codec))],
            )
            msg = ask(
                peer,
                space,
                choice,
                "继续核对",
                server,
                [
                    helper["plan_entry"](name, start=last),
                    ("find_in_files", dict(file=name, query=token, offset=0)),
                ],
            )
            assert token in replay(server.calls[1]), msg["details"]["activity"]
            assert all(i["success"] for i in msg["details"]["activity"]), msg
            assert "1 处匹配" in msg["details"]["activity"][-1]["label"]
            print("PASS beyond first 400,000 characters", name)
        try:
            import docx
            import pptx
            import openpyxl
        except ImportError:
            print(
                "Skipped authored Office files (install python-docx, python-pptx and openpyxl)"
            )
            return
        long_doc = docx.Document()
        for i in range(520):
            long_doc.add_paragraph("示例" * 512)
        long_doc.add_paragraph("单独验证992")
        f = io.BytesIO()
        long_doc.save(f)
        owner.api("upload", space=space, files=[upload("长文档.docx", f.getvalue())])
        msg = ask(
            peer,
            space,
            choice,
            "检索",
            server,
            [
                (
                    "find_in_files",
                    dict(file="长文档.docx", query="单独验证992", offset=0),
                )
            ],
        )
        assert (
            "单独验证992" in replay(server.calls[1])
            and "1 处匹配" in msg["details"]["activity"][0]["label"]
        ), msg
        print("PASS DOCX beyond preview text")

        d = docx.Document()
        d.add_picture(io.BytesIO(picture()))
        p = pptx.Presentation()
        p.slides.add_slide(p.slide_layouts[6]).shapes.add_picture(
            io.BytesIO(picture()), 10, 10
        )
        x = openpyxl.Workbook()
        x.active.add_image(openpyxl.drawing.image.Image(io.BytesIO(picture())), "A1")
        for name, doc in [("讲义.docx", d), ("投影.pptx", p), ("测量.xlsx", x)]:
            f = io.BytesIO()
            doc.save(f)
            with zipfile.ZipFile(f) as z:
                position = next(
                    i for i, n in enumerate(z.namelist(), 1) if "/media/image" in n
                )
            owner.api("upload", space=space, files=[upload(name, f.getvalue())])
            msg = ask(
                peer,
                space,
                choice,
                "看看里面的图",
                server,
                [check(name, "list", 0), check(name, "image", position)],
            )
            assert "/media/image" in replay(server.calls[1])
            assert "data:image/jpeg;base64," in replay(server.calls[2])
            assert msg["details"]["activity"][-1]["success"]
            print("PASS embedded image in", name)


if __name__ == "__main__":
    helper["suite"](run)
