"""Test local retrieval in a sizeable personal library, including data past the first index."""

import base64
import contextlib
import runpy
import time
from pathlib import Path

from test_device import Device

helpers = runpy.run_path(str(Path(__file__).with_name("verify-assistant.py")))
ask, upload, replay = helpers["ask"], helpers["upload"], helpers["replay"]


def run(root, exe, server):
    with contextlib.ExitStack() as stack:
        owner, peer = (Device(root / name, exe) for name in ("host", "peer"))
        for device in owner, peer:
            stack.callback(device.stop)
            device.start()
        owner.manage("host", name="本机", ip="127.0.0.1")
        peer.pair(owner, "平板")
        cfg = owner.api(
            "configure",
            input=dict(
                service=dict(
                    name="本地测试",
                    api="chat",
                    endpoint=f"http://127.0.0.1:{server.server_port}/v1",
                    models=[dict(id="test-model")],
                ),
                key="local-test",
            ),
        )
        choice = dict(
            owner.api("overview")["defaults"],
            service=cfg["id"],
            model="test-model",
            web="off",
        )
        project = peer.api("create", kind="project", title="观察记录")["id"]
        folder = "早期资料.txt"
        mark = "资料复核时发现的橄榄石编号 Olivine-9Gj7B"
        body = "冬季观测，云量记录。 Observation notes 5819.\n" * 650 + mark + "\n"
        owner.api("upload", space=project, files=[upload(folder, body.encode())])
        for n in range(12):
            owner.api(
                "upload",
                space=project,
                files=[
                    upload(
                        f"观测结果{n * 12 + k:03}.txt",
                        (
                            "河道流速观测。 Station 85 miles upstream.\n" * 1000
                            + f"干扰样本 {n} {k}"
                        ).encode(),
                    )
                    for k in range(12)
                ],
            )
        for query in (
            "请从项目资料中查橄榄石编号",
            "项目资料里的 Olivine 编号呢",
            "按早期资料.txt核实这个编号",
        ):
            start = time.perf_counter()
            answer = ask(peer, project, choice, query, server, [])
            seconds = time.perf_counter() - start
            assert answer["phase"] == "complete", answer["body"]
            got = replay(server.calls[0])
            assert "9Gj7B" in got and "干扰样本" not in got and "Station 85" not in got
            print(
                f"PASS project 145 original visible, unrelated files excluded ({seconds:.2f}s)"
            )
        huge = "分段汇总.txt"
        end = "插入后半段的拂晓读数 D76X308"
        text = "The northern observatory reports new data.\n" * 59000 + "\n" + end
        raw = text.encode()

        def stage(name, raw):
            handle = owner.api(
                "stage", local=False, input=dict(action="start", size=len(raw))
            )
            key, step = handle["id"], handle["part"]
            for at in range(0, len(raw), step):
                owner.api(
                    "stage",
                    local=False,
                    input=dict(
                        action="append",
                        id=key,
                        offset=at,
                        data=base64.b64encode(raw[at : at + step]).decode(),
                    ),
                )
            done = owner.api("stage", local=False, input=dict(action="finish", id=key))
            owner.api(
                "upload", space=project, files=[dict(upload(name, b""), staged=done)]
            )

        stage(huge, raw)
        answer = ask(
            peer,
            project,
            choice,
            "从分段汇总.txt里找出拂晓读数",
            server,
            [("find_in_files", dict(query="拂晓读数", file=huge, offset=0))],
        )
        assert answer["phase"] == "complete" and len(server.calls) == 2
        got = replay(server.calls[-1])
        assert "D76X308" in got and "干扰样本" not in got, got[-1000:]
        print(
            "PASS query reaches the final bytes of a chunked document without sending the full file"
        )

        # The first character after a preview can be any Unicode codepoint.
        # Also check a long ASCII preamble before a log switches to GB18030.
        issues = []
        for filename, raw_text, codec in (
            ("仪器导出.csv", "A" * 800_000 + "🔬" + "，数据\n" * 45000, "utf-16"),
            ("原始日志.log", "0" * 12081 + "测" * 915503, "gb18030"),
            ("历史记录.tsv", "表" * 913821 + "x" * 700100, "gb18030"),
            (
                "旧版输出.txt",
                "Header\n" * 312000 + "查" * 541672 + "a" * 900011,
                "gb18030",
            ),
            ("次日.txt", "A" * 78000 + "café £" * 431000, "cp1252"),
        ):
            off = len(raw_text.encode())
            key = "Unit-395-Xy"
            stage(filename, (raw_text + key).encode(codec))
            answer = ask(
                peer,
                project,
                choice,
                "只核对" + filename,
                server,
                [
                    ("find_in_files", dict(query=key, file=filename, offset=0)),
                    helpers["plan_entry"](filename, start=off - 30),
                ],
            )
            calls = [replay(c) for c in server.calls]
            expect = raw_text[-5:] + key
            if (
                len(calls) != 3
                or " ".join(expect.split()) not in calls[1]
                or expect.replace("\n", r"\n") not in calls[2]
                or f"位置 {off}" not in calls[1]
                or "1 处匹配" not in answer["details"]["activity"][0]["label"]
            ):
                issues.append(
                    (
                        filename,
                        expect,
                        answer["details"]["activity"],
                        [c[-280:] for c in calls[1:]],
                    )
                )
            else:
                print("PASS large encoded file, search and open match", filename)
        assert not issues, issues


if __name__ == "__main__":
    helpers["suite"](run)
