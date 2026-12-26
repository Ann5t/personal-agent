#!/usr/bin/python3 -I
"""Only the model is scripted. Read the catalog and issue real service tool calls."""
import json
import os
from pathlib import Path
import sys
import time

root = Path(os.environ["CODEX_HOME"])
sequence = 0


def emit(**message):
    print(json.dumps(message), flush=True)


def call(name, key, **args):
    emit(method="item/tool/call", id=key,
         params=dict(threadId=thread, turnId=turn, tool=name,
                     callId=key.removesuffix("-again"), arguments=args))


def finish(text):
    emit(method="item/agentMessage/delta", params=dict(threadId=thread, turnId=turn, delta=text))
    emit(method="turn/completed", params=dict(threadId=thread, turn=dict(id=turn, status="completed")))


for line in sys.stdin:
    msg = json.loads(line)
    if "id" not in msg:
        continue
    op, key = msg.get("method"), msg["id"]
    p = msg.get("params", {})
    if op == "thread/start" and not p["dynamicTools"]:
        emit(id=key, error=dict(code=-32600,
                                message="isolated dynamic tools need baseInstructions and developerInstructions"))
    elif op == "thread/start":
        sequence += 1
        emit(id=key, result=dict(thread=dict(id=f"thread-{sequence}", ephemeral=True), model=p["model"]))
    elif op == "account/read":
        emit(id=key, result=dict(account=dict(type="chatgpt")))
    elif op == "turn/start":
        sequence += 1
        thread, turn = p["threadId"], f"turn-{sequence}"
        emit(id=key, result=dict(turn=dict(id=turn)))
        texts = [item["text"] for item in p["input"] if item["type"] == "text"]
        catalog = [t for t in texts if t.startswith("Reference catalog only.")]
        if not catalog:
            finish("已建工作对话")
            continue
        files = json.loads(catalog[-1].splitlines()[-1])
        asset, = [f["asset"] for f in files if f["scope"] == "project" and f["name"] == "里程.csv"]
        interrupt = not any("请重新核算" in t for t in texts)
        call("read_material", "source", asset=asset, part=1, query="", page=0)
    elif op is not None:
        emit(id=key, result={})
    elif key == "source":
        text = json.dumps(msg["result"]["contentItems"], ensure_ascii=False)
        if not msg["result"]["success"] or not all(s in text for s in ("173", "281")):
            finish("没有读到两行项目资料")
            continue
        # The test terminates the first executor on its start event, before
        # this sleep ends. It does not guess when the executor will be ready.
        code = ("import time; time.sleep(60)\n" if interrupt else "") + (
            f"print(sum(map(int, open('/input/{asset}'))))")
        args = dict(run=0, part=1, program=code, inputs=[asset], filename="合计.csv")
        call("compute", "sum", **args)
    elif key == "sum" and interrupt:
        if msg["result"]["success"] or "Completion is unknown" not in str(msg["result"]):
            finish("未观察到派发后中断")
            continue
        (root / "unconfirmed").touch()
        # Replay only after the selected worker is back and could actually run.
        for _ in range(600):
            if (root / "reconnected").exists():
                break
            time.sleep(.05)
        else:
            raise TimeoutError("worker did not return")
        call("compute", "sum-again", **args)
    elif key == "sum-again" and interrupt:
        if msg["result"]["success"]:
            finish("重复调用意外成功")
        else:
            call("compute", "changed-id", **args)
    elif key == "changed-id":
        finish("计算未确认" if not msg["result"]["success"] else "换号后意外成功")
    elif key == "sum":
        first = msg["result"]
        call("compute", "sum-again", **args)
    elif key == "sum-again":
        finish("已交付合计" if first["success"] and msg["result"] == first else "重复读取不一致")
