"""A scripted provider exercises the real multi-turn tool protocol on isolated devices.
All prompts, files, vendor state and network responses are synthetic.
"""
import argparse
import base64
import contextlib
import json
import os
from pathlib import Path
import tempfile
import threading
import time
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from test_device import Device, wait


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        cfg = self.server
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        number = len(cfg.calls)
        cfg.calls.append(req)
        if cfg.gate and number == 1:
            cfg.gate.wait(timeout=8)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        try:
            self.end_headers()
        except ConnectionError:
            # Tests can intentionally kill an in-flight client, after the
            # provider has received its request but before the reply starts.
            return

        def emit(data):
            if data.get('type') == 'response.completed':
                data["response"]["usage"] = dict(input_tokens=109, output_tokens=42,
                    input_tokens_details=dict(cached_tokens=13), output_tokens_details=dict(reasoning_tokens=22))
            if data.get("choices") and data["choices"][0].get("finish_reason"):
                data["usage"]=dict(prompt_tokens=109, completion_tokens=42, prompt_cache_hit_tokens=13,
                                   completion_tokens_details=dict(reasoning_tokens=22))
            self.wfile.write(b"data: " + json.dumps(data, ensure_ascii=False).encode() + b"\n\n")

        try:
            if number < len(cfg.actions):
                name, params = cfg.actions[number]
                args = json.dumps(params, ensure_ascii=False)
                tag = f"local_call_{number}"
                if self.path == "/responses":
                    items = [{"type": "reasoning", "encrypted_content": "opaque-test-012"},
                             dict(type="function_call", call_id=tag, arguments=args, name=name, status="completed")]
                    emit(dict(type="response.completed", response={"output": items}))
                else:
                    def chunk(delta, reason=None):
                        emit({"choices": [dict(delta=delta, finish_reason=reason)]})
                    chunk({"reasoning_content": "private-test-"})
                    chunk({"reasoning_content": "456"})
                    chunk({"tool_calls": [dict(index=0, id=tag, type="function",
                                               function=dict(name=name, arguments=args[:6]))]})
                    chunk({"tool_calls": [dict(index=0, function=dict(arguments=args[6:]))]}, "tool_calls")
            elif self.path == "/responses":
                emit(dict(type="response.output_text.delta", delta=getattr(cfg, "answer", "核对完毕")))
                emit(dict(type="response.completed", response={"output": []}))
            else:
                emit(dict(choices=[dict(delta=dict(content=getattr(cfg, "answer", "核对完毕")), finish_reason="stop")]))
            self.wfile.write(b"data: [DONE]\n\n")
        except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
            pass


def upload(name, raw):
    return {"name": name, "data": base64.b64encode(raw).decode(), "mime": "", "shared": True}


def ask(d, space, choice, text, server, actions, *, pause=False):
    server.calls = []
    server.actions = actions
    server.gate = threading.Event() if pause else None
    sent = d.api("send", input=dict(space=space, text=text, request=str(uuid.uuid4()), choice=choice, allow_service=True))

    def answer():
        entries = d.api("thread", id=space)["messages"]
        return next((m for m in entries if m["id"] == sent["answer"] and
                     m["phase"] not in {"pending", "running"}), None)
    if pause:
        wait(lambda: len(server.calls) == 2)
        return sent["answer"], answer
    return wait(answer, timeout=50)


def replay(call):
    return json.dumps(call.get("messages", call.get("input")), ensure_ascii=False)


def plan_entry(file, mode="text", start=0, length=128):
    return "read_file", dict(file=file, mode=mode, start=start, length=length)


def exercise(root, exe, server):
    with contextlib.ExitStack() as stack:
        owner, peer = (Device(root / n, exe) for n in ["owner", "phone"])
        for d in [owner, peer]:
            stack.callback(d.stop)
            d.start()
        owner.manage("host", name="主设备", ip="127.0.0.1")
        peer.pair(owner, "平板")
        first = ("list_files", {"pattern": "", "offset": 0})
        for proto in ["deepseek", "responses", "chat"]:
            model = {"id": "model-" + proto, "name": proto, "images": True}
            api = owner.api("configure", input={"service": {"name": proto, "api": proto,
                "endpoint": f"http://127.0.0.1:{server.server_port}", "models": [model]}, "key": "local-test"})
            choice = dict(peer.api("overview")["defaults"], service=api["id"], model=model["id"], web="off")
            project = owner.api("create", kind="project", title=proto)["id"]
            other = owner.api("create", kind="project", title="另一个项目")["id"]
            owner.api("upload", space=other, files=[upload("绝对私有.txt", b"OTHER-SCOPE-77")])
            offset = 610012
            docs = owner.api("upload", space=project, files=[
                upload("设备.dat", b"\0\x01\x03\x04\x9f\x80\x07\x08"),
                upload("m.txt", b"z" * offset + "重要标记Cq439".encode())])
            assert len(docs) == 2
            tools = [first, ("find_in_files", dict(file="m.txt", query="Cq439", offset=0)),
                     plan_entry("m.txt", start=offset), plan_entry("设备.dat", "hex", 2, 3),
                     plan_entry("绝对私有.txt")]
            ans = ask(peer, project, choice, "核对所有测点", server, tools)
            assert ans["phase"] == "complete" and ans["body"] == "核对完毕", ans
            assert len(server.calls) == 6
            assert "Cq439" not in replay(server.calls[0])
            assert "设备.dat" in replay(server.calls[1])
            assert "重要标记Cq439" in replay(server.calls[2])
            assert replay(server.calls[3]).count("重要标记Cq439") >= 2
            assert "03 04 9f" in replay(server.calls[4])
            assert "未找到文件" in replay(server.calls[5])
            assert not any("OTHER-SCOPE-77" in replay(c) for c in server.calls)
            assert len(ans["details"]["activity"]) == 5
            assert ans["details"]["model_calls"] == 6
            assert ans["details"]["usage"] == dict(reports=6, input=654, output=252, cached=78, reasoning=132)
            assert not ans["details"]["activity"][-1]["success"]
            assert 'private-test-' not in json.dumps(ans) and 'opaque-test-' not in json.dumps(ans)
            for j,req in enumerate(server.calls[1:]):
                data = replay(req)
                assert data.count(f"local_call_{j}") == 2
                assert ("private-test-456" in data) == (proto == "deepseek")
                assert ("opaque-test-012" in data) == (proto == "responses")
            print("PASS", proto, "list, search past index, re-read, binary byte range, isolation, provenance")
            repeated = ask(peer, project, choice, "继续看原件", server, [first, first])
            assert repeated["phase"] == "complete" and not repeated["details"]["activity"][1]["success"]
            assert not server.calls[-1].get("tools")
            assert not any("private-test-456" in replay(c) for c in server.calls[:1])
            print("PASS", proto, "repetition limit and private state")
            identifier, answer = ask(peer, project, choice, "再看看", server, [first, plan_entry("m.txt")], pause=True)
            assert owner.api("stop", id=identifier)
            server.gate.set()
            assert wait(answer)["phase"] == "stopped"
            time.sleep(.32)
            assert len(server.calls) == 2
            print("PASS", proto, "stop from second client")
            invalid = ask(peer, project, choice, "核对其他", server, [("unexpected_operation", {})])
            assert invalid["phase"] == "failed"
            assert len(server.calls) == 1
            print("PASS", proto, "unoffered operation rejected")


def suite(run):
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    args = parser.parse_args()
    with ThreadingHTTPServer(("127.0.0.1", 0), Provider) as provider:
        threading.Thread(target=provider.serve_forever, daemon=True).start()
        try:
            with tempfile.TemporaryDirectory(prefix="pa-steps-", dir=os.getenv("PA_LAB")) as home:
                run(Path(home), args.exe, provider)
        finally:
            provider.shutdown()


if __name__ == "__main__":
    suite(exercise)
