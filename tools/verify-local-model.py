"""Smoke-test a real, already running loopback LLM. Only synthetic text is used.
Example: python tools/verify-local-model.py ./personal-agent --port 18544
"""

import argparse
import base64
from pathlib import Path
import tempfile
import time
import uuid

from test_device import Device

parser = argparse.ArgumentParser()
parser.add_argument("executable", type=Path)
parser.add_argument(
    "--port", type=int, required=True, choices=range(1, 65536), metavar="PORT"
)
parser.add_argument("--api", choices=["chat", "responses"], default="chat")
parser.add_argument(
    "--recheck", action="store_true", help="Follow up by asking for the original sentence."
)
args = parser.parse_args()


def exercise(device):
    service = dict(
        name="本机模型",
        api=args.api,
        endpoint=f"http://127.0.0.1:{args.port}/v1",
        models=[],
    )
    models = device.api("discover", input={"service": service})
    assert len(models) == 1, "Please run this against a single test model."
    service["models"] = models
    print("Found", models[0]["id"], flush=True)
    device.api("configure", input={"service": service})
    defaults = device.api("overview")["defaults"]
    space = device.api("create", kind="project", title="志愿服务")["id"]
    text = "周六志愿服务的签到地点是松林楼 407 室，集合时间是上午 9 点 15 分。"
    file = dict(
        name="志愿服务通知.txt",
        mime="text/plain",
        data=base64.b64encode(text.encode()).decode(),
        shared=True,
    )
    doc = device.api("upload", space=space, files=[file])[0]
    questions = ["周六志愿服务的签到地点是几号房间？只回答房间号。", "那要几点到？请简短回答。"]
    if args.recheck:
        questions.append("请引用通知里含有集合时间的完整原文，不要推算。")
    for i, question in enumerate(questions):
        answer = device.api(
            "send",
            input=dict(
                request=str(uuid.uuid4()), space=space, choice=defaults, text=question
            ),
        )["answer"]
        end = time.monotonic() + 135
        seen = set()
        while time.monotonic() < end:
            thread = device.api("thread", id=space)
            msg = next(m for m in thread["messages"] if m["id"] == answer)
            seen.add((msg["phase"], len(msg["body"])))
            if msg["phase"] not in ("running", "pending"):
                break
            time.sleep(0.08)
        assert msg["phase"] == "complete" and msg["body"].strip(), (
            msg["phase"],
            msg["details"].get("error"),
        )
        citations = msg["details"]["citations"]
        assert any(
            c.get("id") == doc["id"] and c.get("excerpt") == text for c in citations
        )
        print("Reply", i + 1, "updates", len(seen), repr(msg["body"][:230]), flush=True)
    device.stop()
    device.start()
    assert len(device.api("thread", id=space)["messages"]) == 2 * len(questions)
    print(
        f"PASS: discovery, {len(questions)} turns, source excerpt and restart. "
        "Check the answers against 407 and 09:15 separately."
    )


with tempfile.TemporaryDirectory() as directory:
    test = Device(Path(directory), args.executable)
    try:
        exercise(test.start())
    finally:
        test.stop()
