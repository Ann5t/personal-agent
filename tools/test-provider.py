"""Loopback-only deterministic fixture for UI tests. Never bundled with the app."""
import argparse
import json
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlsplit


class Fixture(BaseHTTPRequestHandler):
    def log_message(self, fmt, *args):
        pass

    def data(self, value, status=200):
        encoded = json.dumps(value, ensure_ascii=False).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(encoded)))
        self.end_headers()
        self.wfile.write(encoded)

    def do_GET(self):
        if urlsplit(self.path).path.rstrip("/").endswith("/models"):
            self.data({"data": [
                {"id": "qa", "name": "本机测试模型",
                 "effort": {"supported_levels": ["low", "medium", "high"]},
                 "input_modalities": ["text", "image"], "tools": ["web_search"]}
            ]})
        else:
            self.data({}, 404)

    def do_POST(self):
        n = int(self.headers.get("Content-Length", "0"))
        if not 0 < n <= 40 * 1024 * 1024:
            return self.data({}, 400)
        payload = json.loads(self.rfile.read(n))
        messages = payload.get("messages") or payload.get("input") or []
        if not messages:
            return self.data({}, 400)
        content = messages[-1]["content"]
        text = content if isinstance(content, str) else content[0].get("text", "")
        images = 0 if isinstance(content, str) else len(content) - 1
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()

        def emit(value):
            raw = value if isinstance(value, str) else json.dumps(value, ensure_ascii=False)
            self.wfile.write(("data: " + raw + "\n\n").encode())
            self.wfile.flush()

        if payload.get("tools") and "device mean" in text.lower():
            delay = 8 if "slow" in text.lower() else 1.5
            code = ("import statistics, time\nprint('reading')\n"
                    f"time.sleep({delay})\nprint(statistics.mean([62,71,85,90]))")
            args = json.dumps({"device": "device_1", "title": "计算四天流量的平均值", "code": code}, ensure_ascii=False)
            if "input" in payload:
                emit({"type": "response.completed", "response": {"output": [
                    {"type": "function_call", "status": "completed", "name": "propose_python", "arguments": args}
                ]}})
            else:
                for index, value in enumerate([args[:27], args[27:]]):
                    func = {"arguments": value}
                    if not index:
                        func["name"] = "propose_python"
                    emit({"choices": [{"delta": {"tool_calls": [{"index": 0, "function": func}]}}]})
                emit({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]})
                emit("[DONE]")
            return

        parts = ["**接口测试**\n\n", "收到了", "本次", "问题"]
        if "七点" in text:
            parts += ["。资料中写的是", "晚上七点"]
        if images:
            parts += ["，以及 ", str(images), " 张图片"]
        parts += ["。"]
        try:
            for part in parts:
                if "input" in payload:
                    emit({"type": "response.output_text.delta", "delta": part})
                else:
                    emit({"choices": [{"delta": {"content": part}}]})
                time.sleep(0.25)
            if "input" in payload:
                emit({"type": "response.completed"})
            else:
                emit("[DONE]")
        except (BrokenPipeError, ConnectionResetError):
            pass


if __name__ == "__main__":
    args = argparse.ArgumentParser()
    args.add_argument("--port", type=int, default=18480)
    address = ("127.0.0.1", args.parse_args().port)
    ThreadingHTTPServer(address, Fixture).serve_forever()
