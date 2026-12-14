"""Two real app processes and loopback-only providers. No real accounts or quota."""
import argparse
import json
import tempfile
import threading
import time
import uuid
from datetime import datetime, timedelta, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from test_device import Device, wait


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        state = self.server
        case, day = state.case, state.day
        if self.path == "/brave/web/search":
            state.queries.append(request["q"])
            self.send_response(503 if case == "native" else 200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            results = [
                dict(title="today", description="new-summary", url="https://example.org/today", page_age=day),
                dict(title="old", description="outdated-summary", url="https://example.org/old", page_age="2001-01-01"),
            ]
            self.wfile.write(json.dumps({"web": {"results": results}}).encode())
            return
        assert self.path == "/chat/completions"
        state.calls.append(request)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()

        def emit(**choice):
            self.wfile.write(("data: " + json.dumps(dict(choices=[choice])) + "\n\n").encode())
            self.wfile.flush()

        call = dict(type="deepseek_web_search", status="failed" if case == "error" else "completed",
                    sources=[dict(title="日报", url="https://example.org/report", snippet="report",
                                  published_at="2001-01-01" if case == "stale" else state.midnight)])
        native = case in {"native", "stale", "error"}
        if native:
            emit(delta={}, server_tool_event=dict(type="call_started", call=call))
            emit(delta={}, server_tool_event=dict(type="call_completed", call=call))
        if case == "annotation":
            emit(delta={"annotations": [{"type": "url_citation", "url_citation": call["sources"][0]}]})
        emit(delta=dict(content="已核对" if case in {"native", "independent", "off"} else "虚构旧新闻"))
        time.sleep(.18)  # Give the other paired device time to check the in-progress body.
        delta = {"server_tool_calls": [{"calls": [call]}]} if native else {}
        emit(delta=delta, finish_reason="stop")
        self.wfile.write(b"data: [DONE]\n\n")


def verify(root, exe, server):
    host = Device(root / "server", exe)
    phone = Device(root / "phone", exe)
    try:
        host.start()
        phone.start()
        host.manage("host", name="主设备", ip="127.0.0.1")
        phone.pair(host, "手机")
        base = f"http://127.0.0.1:{server.server_port}"
        model = {"id": "deepseek-flash", "name": "DeepSeek", "native_search": True, "effort": ["max"]}
        ds = host.api("configure", input={"service": {"name": "DeepSeek", "api": "deepseek",
                      "endpoint": base, "models": [model]}, "key": "local-test"})["id"]
        brave = host.api("configure", input={"service": {"name": "Brave", "api": "brave",
                         "endpoint": base + "/brave", "models": []}, "key": "local-test"})["id"]
        defaults = phone.api("overview")["defaults"]
        assert defaults["service"] == ds
        for case in ["native", "independent", "stale", "error", "annotation", "missing", "off"]:
            zone = timezone(timedelta(hours=8))
            now = datetime.now(zone)
            server.case = case
            server.day = day = now.date().isoformat()
            server.midnight = now.replace(hour=0, minute=1).astimezone(timezone.utc).isoformat()
            multi = case in {"native", "independent"}
            web = "multiple" if multi else "off" if case == "off" else "model"
            choice = dict(defaults, web=web, sources=[brave] if multi else [], effort="max")
            question = "搜索一下今日ai资讯"
            lookup = len(server.queries)
            sent = phone.api("send", input=dict(request=str(uuid.uuid4()), text=question, choice=choice,
                             offset_minutes=480, public_query="今日ai资讯" if multi else ""))
            def finished():
                row = host.api("thread", id=sent["space"])["messages"][-1]
                assert "虚构旧新闻" not in row["body"]
                return row if row["phase"] not in {"pending", "running"} else None
            row = wait(finished)
            payload = server.calls[-1]
            details = row["details"]
            assert payload["messages"][-1] == {"role": "user", "content": question}
            assert len(server.queries) == lookup + int(multi)
            if case == "off":
                assert not details["native_search"] and not details.get("search_day")
                assert not non_workspace_tools(payload)
                continue
            system = payload["messages"][0]
            assert system["role"] == "system" and day in system["content"] and "UTC+08:00" in system["content"]
            assert details["native_search"] and details["search_day"]["date"] == day
            assert [item["type"] for item in non_workspace_tools(payload)] == ["deepseek_web_search", "deepseek_read_url"]
            assert payload["reasoning_effort"] == "max"
            checks = details["checks"]
            records = [item for item in checks if item["native"]]
            assert len(records) == int(case in {"native", "error", "stale"})
            if multi:
                assert server.queries[-1] == "今日ai资讯 " + day
                assert row["phase"] == "complete" and row["body"] == "已核对"
                if case == "native":
                    assert checks[0]["error"] and records[0]["count"] == 1
                    assert len(details["citations"]) == 1 and len(payload["messages"]) == 2
                else:
                    assert "new-summary" in payload["messages"][-2]["content"]
                    assert "outdated-summary" not in json.dumps(payload)
                    assert len(details["citations"]) == 2
            else:
                assert row["phase"] == "failed" and not row["body"] and day in details["error"]
                if case == "error":
                    assert records[0]["error"]
        assert len(server.calls) == 7
        print("PASS: DeepSeek tools, local date, native receipts vs annotations, partial outages, stale evidence, offline")
    finally:
        phone.stop()
        host.stop()


def non_workspace_tools(payload):
    allowed = {"list_files", "read_file", "find_in_files", "write_file", "edit_file", "read_work_file", "read_archive", "recall", "read_media", "open_page", "review_in_parallel", "find_work_files", "remove_work_file"}
    return [t for t in payload.get("tools", []) if t.get("type") != "function"
            or t.get("function", {}).get("name") not in allowed]


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("executable", type=Path)
    with ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server:
        server.calls = []
        server.queries = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            with tempfile.TemporaryDirectory(prefix="pa-day-") as temp:
                verify(Path(temp), parser.parse_args().executable, server)
        finally:
            server.shutdown()
