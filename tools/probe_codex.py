"""Opt-in Codex stdio smoke test. No credentials, account details or model text printed."""

import argparse
import json
import os
import queue
import shutil
import subprocess
import tempfile
import threading


def probe(args, home, resume=None):
    live = args.live
    env = dict(os.environ)
    if not live:
        env["CODEX_HOME"] = home
    for k in ("OPENAI_API_KEY", "CODEX_API_KEY", "CODEX_ACCESS_TOKEN"):
        env.pop(k, None)
    proc = subprocess.Popen(
        [shutil.which("codex"), "app-server", "--stdio"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        env=env,
        cwd=home,
        text=True,
        encoding="utf8",
    )
    lines = queue.Queue()

    def read():
        for line in proc.stdout:
            lines.put(line)
        lines.put(None)

    threading.Thread(target=read, daemon=True).start()

    def send(**msg):
        proc.stdin.write(json.dumps(msg) + "\n")
        proc.stdin.flush()

    def receive():
        line = lines.get(timeout=60)
        if not line:
            raise RuntimeError("server closed")
        msg = json.loads(line)
        if "method" in msg and "id" in msg:
            send(id=msg["id"], error=dict(code=-32601, message="Not supported"))
        return msg

    def call(i, method, **params):
        send(id=i, method=method, params=params)
        while True:
            msg = receive()
            if msg.get("id") == i and "method" not in msg:
                if "error" in msg:
                    raise RuntimeError((method, msg["error"]["code"]))
                return msg["result"]

    try:
        call(
            1, "initialize", clientInfo=dict(name="personal_agent_probe", version="0.1")
        )
        send(method="initialized")
        account = call(2, "account/read", refreshToken=False)["account"]
        print("account type:", account and account["type"], flush=True)
        if not live:
            assert account is None
            kind = "chatgptDeviceCode" if args.device else "chatgpt"
            login = call(3, "account/login/start", type=kind)
            assert login["type"] == kind
            if args.device:
                assert login.get("userCode") and login.get("verificationUrl")
            else:
                assert login["authUrl"].startswith("https://auth.openai.com/")
            print(
                "cancel:",
                call(4, "account/login/cancel", loginId=login["loginId"]).get("status"),
            )
            return
        assert account and account["type"] == "chatgpt"
        models = call(3, "model/list")["data"]
        print(
            "models:",
            [m["model"] for m in models if "gpt" in m["model"]][:10],
            flush=True,
        )
        if not args.turn:
            return
        if resume:
            thread = call(
                4,
                "thread/resume",
                threadId=resume,
                model=args.turn,
                cwd=home,
                approvalPolicy="never",
                sandbox="read-only",
                config={"web_search": "disabled"},
            )
            assert thread["thread"]["id"] == resume
        else:
            thread = call(
                4,
                "thread/start",
                ephemeral=not args.restart,
                approvalPolicy="never",
                sandbox="read-only",
                cwd=home,
                config={"web_search": "disabled"},
                model=args.turn,
            )
        print("selected", thread["model"], flush=True)
        tid = thread["thread"]["id"]

        def turn(i, prompt, want):
            info = call(
                i,
                "turn/start",
                threadId=tid,
                effort="low",
                input=[dict(type="text", text="No tools. " + prompt)],
            )
            turn_id = info["turn"]["id"]
            if want is None:
                send(
                    id=i + 1,
                    method="turn/interrupt",
                    params=dict(threadId=tid, turnId=turn_id),
                )
            chunks = []
            usage = False
            done = False
            ack = want is not None
            while not (done and ack):
                msg = receive()
                if not ack and msg.get("id") == i + 1 and "method" not in msg:
                    assert "error" not in msg
                    ack = True
                name = msg.get("method")
                params = msg.get("params") or {}
                if params.get("threadId") != tid:
                    continue
                if (
                    name == "item/agentMessage/delta"
                    and params.get("turnId") == turn_id
                ):
                    chunks.append(params["delta"])
                if (
                    name == "thread/tokenUsage/updated"
                    and params.get("turnId") == turn_id
                ):
                    usage = True
                if name == "turn/completed" and params["turn"]["id"] == turn_id:
                    expected = "interrupted" if want is None else "completed"
                    assert params["turn"]["status"] == expected
                    if want is not None:
                        assert "".join(chunks).strip() == want, (
                            "unexpected synthetic reply"
                        )
                    print("verified", expected, "usage event", usage)
                    done = True

        if args.interrupt:
            turn(5, "Write a paragraph about apples.", None)
        marker = "PA_" + str(os.getpid())
        if resume:
            try:
                turn(7, "Reply only with the marker from my last message.", marker)
            finally:
                call(8, "thread/archive", threadId=resume)
                print("archived synthetic thread")
        elif args.restart:
            turn(
                7,
                "Remember " + marker + " in this conversation only. Reply exactly OK.",
                "OK",
            )
            return tid
        else:
            turn(7, "Reply with exactly PA_OK.", "PA_OK")
    finally:
        proc.stdin.close()
        try:
            proc.wait(timeout=4)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument(
        "--live", action="store_true", help="Check existing Codex login and models"
    )
    modes.add_argument(
        "--device", action="store_true", help="Start and cancel device login"
    )
    parser.add_argument(
        "--turn", metavar="MODEL", help="Send one synthetic request using --live"
    )
    tests = parser.add_mutually_exclusive_group()
    tests.add_argument(
        "--restart",
        action="store_true",
        help="Create, resume and archive a synthetic thread",
    )
    tests.add_argument(
        "--interrupt",
        action="store_true",
        help="Interrupt a synthetic turn before the normal test",
    )
    args = parser.parse_args()
    if (args.restart or args.interrupt) and not args.turn:
        parser.error("test needs --turn MODEL")
    if args.turn and not args.live:
        parser.error("--turn requires --live")
    with tempfile.TemporaryDirectory() as tmp:
        tid = probe(args, tmp)
        if tid:
            probe(args, tmp, tid)
