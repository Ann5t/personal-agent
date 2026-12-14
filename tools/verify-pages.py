"""Validate page 300 without a complete client index or a model with vision."""

import contextlib
from pathlib import Path
import runpy

from test_device import Device

fixture = runpy.run_path(str(Path(__file__).with_name("verify-assistant.py")))


def book(n):
    # Self-contained test PDF. No system fonts, PDF generator or network.
    kids = " ".join(f"{4 + 2 * i} 0 R" for i in range(n))
    objs = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        f"<< /Type /Pages /Kids [ {kids} ] /Count {n} >>",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
    ]
    for i in range(n):
        script = f"BT /F 12 Tf 30 700 Td (Lab-{i + 1}-record) Tj ET\n"
        objs += [
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 500 750] "
            "/Resources << /Font << /F 3 0 R >> >> /Contents "
            + str(5 + 2 * i)
            + " 0 R >>",
            f"<< /Length {len(script)} >>\nstream\n{script}endstream",
        ]
    data = bytearray(b"%PDF-1.4\n")
    xref = ["0000000000 65535 f \n"]
    for i, obj in enumerate(objs):
        xref.append(f"{len(data):010} 00000 n \n")
        data.extend(f"{i + 1} 0 obj\n{obj}\nendobj\n".encode())
    pos = len(data)
    data.extend(
        f"xref\n0 {len(xref)}\n{''.join(xref)}trailer\n<< /Size {len(xref)} /Root 1 0 R >>\nstartxref\n{pos}\n%%EOF\n".encode()
    )
    return bytes(data)


def run(root, exe, server):
    with contextlib.ExitStack() as stack:
        host, other = [Device(root / x, exe) for x in ["host", "phone"]]
        for d in [host, other]:
            stack.callback(d.stop)
            d.start()
        host.manage("host", name="主设备", ip="127.0.0.1")
        other.pair(host, "手机")
        other.api(
            "configure",
            input=dict(
                service=dict(
                    name="仅文字",
                    api="chat",
                    models=[dict(id="text", images=False)],
                    endpoint=f"http://127.0.0.1:{server.server_port}",
                ),
                key="qa",
            ),
        )
        project = host.api("create", kind="project", title="公开原件")["id"]
        choice = other.api("overview")["defaults"]
        sample = fixture["upload"]("record.pdf", book(307))
        sample["pages"] = ["Initial partial excerpt"] * 240
        other.api("upload", space=project, files=[sample])

        def ask(question, actions):
            row = fixture["ask"](other, project, choice, question, server, actions)
            assert row["phase"] == "complete", row["details"]["error"]
            return row["details"], fixture["replay"](server.calls[-1])

        details, text = ask("请从项目资料 record.pdf 第 300 页读取标记", [])
        assert "Lab-300-record" in text and "Lab-1-record" not in text, text[-900:]
        assert details["citations"][0]["page"] == 300
        print(
            "PASS: direct, pinned original page 300 rather than the first 240 indexed pages"
        )
        details, text = ask(
            "再检查原文",
            [
                (
                    "read_file",
                    dict(file="record.pdf", mode="page_text", start=305, length=3),
                )
            ],
        )
        assert all(f"Lab-{i}-record" in text for i in [305, 306, 307]), text[-800:]
        print("PASS: text-only model can read the last three original pages")
        details, text = ask(
            "查正文标记",
            [
                (
                    "find_in_files",
                    dict(file="record.pdf", query="Lab-298-record", offset=0),
                )
            ],
        )
        assert any(c["page"] == 298 for c in details["citations"]), text[-600:]
        print("PASS: term in a non-indexed section routes to the right page")
        details, text = ask(
            "看看有没有下一页",
            [("read_file", dict(file="record.pdf", mode="page", start=309, length=1))],
        )
        assert not details["activity"][-1]["success"] and "超出范围" in text
        print("PASS: a nonexistent page does not silently yield page one")

        # A previous attachment can consume nearly the entire shared index.
        # Any positive index length used to be mistaken for the whole book.
        short = fixture["upload"]("second.pdf", book(27))
        short["pages"] = ["Lab-1-record", "Lab-2"]
        other.api("upload", space=project, files=[short])
        details, text = ask(
            "在second.pdf中找记录",
            [
                (
                    "find_in_files",
                    dict(file="second.pdf", query="Lab-27-record", offset=0),
                )
            ],
        )
        assert any(
            c.get("page") == 27 and c["title"] == "second.pdf"
            for c in details["citations"]
        ), text[-700:]
        details, text = ask(
            "取出second.pdf的后半部分",
            [
                (
                    "read_file",
                    dict(file="second.pdf", mode="text", start=245, length=550),
                )
            ],
        )
        assert "Lab-26-record" in text and "Lab-27-record" in text, text[-700:]
        print("PASS: full read and search through a short client index")


if __name__ == "__main__":
    fixture["suite"](run)
