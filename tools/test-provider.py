"""Loopback-only deterministic fixture for UI tests. Never bundled with the app."""
import argparse
import json
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit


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
        raw = self.rfile.read(n)
        if self.path.endswith("/search"):
            if self.path.startswith("/index/"):
                query = parse_qs(raw.decode()).get("q", [""])[0]
                if not query:
                    return self.data({}, 400)
                rows = {
                    "a": ("开放公告", "阅览室周五晚上七点开放"),
                    "b": ("图书馆日历", "周六下午两点可预约"),
                    "c": ("闭馆安排", "周一闭馆维护"),
                }
                which = self.path.split("/")[2]
                keys = {"1": "ab", "2": "ac", "3": "bc"}.get(which, "ab")
                if getattr(self.server, "changes", False) and query == "library timetable hours":
                    rows["d"] = ("图书馆延时开放通知", "新馆周五晚上延长开放一小时")
                    keys += "d"
                return self.data({"results": [
                    {"url": f"https://library.example.org/{k}?utm_source={which}", "title": rows[k][0],
                     "content": rows[k][1]} for k in keys
                ]})
            return self.data({}, 404)
        payload = json.loads(raw)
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

        work = None
        if messages[0]["role"] == "system":
            segments = text.rsplit("这项工作的记录（含补充要求、待核对材料和回执）\n", 1)
            if len(segments) == 2:
                work = json.loads(segments[1])
        if payload.get("tools") and ("device mean" in text.lower() or "plot readings" in text.lower()) and not (work and work["设备回执"]):
            delay = 8 if "slow" in text.lower() else 1.5
            code = ("import statistics, time\nprint('reading')\n"
                    f"time.sleep({delay})\nprint(statistics.mean([62,71,85,90]))")
            title = "计算四天流量的平均值"
            if "plot readings" in text.lower():
                title = "整理读数并计算变化"
                code = ("import io, csv, time\n"
                        "rows = csv.reader(io.StringIO(input_data.decode('utf-8-sig')))\n"
                        "next(rows)\n"
                        "print('秒,读数 (mV),两倍读数')\n"
                        "for row in rows:\n"
                        "    print(row[0], row[1], 2 * float(row[1]), sep=',')\n"
                        "time.sleep(1.4)")
            if "device mean binary" in text.lower():
                title = "检查原始采样"
                code = ("import hashlib, time\n"
                        "print('reading', flush=True)\n"
                        "sha=hashlib.sha256()\n"
                        "while chunk := input_file.read(8192):\n"
                        "    sha.update(chunk)\n"
                        "input_file.seek(0)\n"
                        "data=input_file.read(1250000)\n"
                        "print(sha.hexdigest())\n"
                        "time.sleep(1.7)\n"
                        "emit('二进制副本.raw',data)\n"
                        "emit('尾部字节.txt', str(data[-1]))")
            args = json.dumps({"device": "device_1", "title": title, "code": code}, ensure_ascii=False)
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
        if "开放公告" in text:
            parts = ["阅览室在周五晚上七点开放。", "[开放公告](https://library.example.org/a)"]
        if images:
            parts += ["，以及 ", str(images), " 张图片"]
        parts += ["。"]
        if work:
            if work["补充要求"]:
                answer = "已按补充要求调整。只保留周末的课程。"
            elif work["设备回执"]:
                item = work["设备回执"][-1]
                answer = "已取得设备结果。\n\n" + item["原始输出节选"] if item["实际状态"] == "completed" else "未取得确认结果。"
            elif work["本次分工"]:
                first = work["本次分工"] == "核对日期"
                time.sleep(.38 if first else (39 if "slow" in text else 2.7))
                answer = "周五下午截止" if first else "费用 30 元"
            elif work["已收到的分析结果"]:
                answer = "，".join(item["返回"] for item in work["已收到的分析结果"]) + "。"
            else:
                answer = json.dumps({"action": "divide", "jobs": ["核对日期", "检查费用"]}, ensure_ascii=False)
            parts = [answer]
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
    args.add_argument("--changes", action="store_true")
    config = args.parse_args()
    server = ThreadingHTTPServer(("127.0.0.1", config.port), Fixture)
    server.changes = config.changes
    server.serve_forever()
