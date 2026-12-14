"""Exercise actual network requests via synthetic loopback search and model APIs."""
import argparse
import contextlib
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import runpy
import tempfile
import threading
import time
from urllib.parse import parse_qs
import uuid

from test_device import Device, wait

base = runpy.run_path(str(Path(__file__).with_name("test-provider.py")))
terms = "公开 校历"
private = "个人日程，学号 10002233"
routes = ["/res/v1/web/search", "/tavily/search", "/v1/tools/search", "/meta/search"]


class Search(base["Fixture"]):
    def do_POST(self):
        raw = self.rfile.read(int(self.headers["Content-Length"])).decode()
        if self.path == "/chat/completions":
            self.server.questions.append(json.loads(raw))
            return self.data({"choices": [{"message": {"content": "校历 [查看](https://school.example/x)。"},
                                             "finish_reason": "stop"}]})
        if self.path not in routes:
            return self.data({}, 404)
        idx = routes.index(self.path)
        auth = self.headers.get("X-Subscription-Token" if idx == 0 else "Authorization", "")
        if auth != ["b0", "Bearer t1", "Bearer d2", ""][idx]:
            return self.data({}, 401)
        if idx == 3:
            valid = parse_qs(raw) == {"q": [terms], "format": ["json"]}
        else:
            body = json.loads(raw)
            field = "q" if idx == 0 else "query"
            valid = body.get(field) == terms and all(isinstance(v, (int, bool)) or k in
                    (field, "search_depth") for k, v in body.items())
        with self.server.lock:
            self.server.calls.append((idx, valid and private not in raw))
            attempt = sum(1 for n, _ in self.server.calls if n == idx)
        if attempt == 1 and idx < 3:
            try:
                self.server.three.wait(3)
            except threading.BrokenBarrierError:
                return self.data({}, 500)
        if idx == 1 and attempt == 1:
            return self.data({"detail": "sensitive"}, 504)
        time.sleep(.15)
        hits = [{"title": title, "url": f"https://school.example/{title}?utm_medium={idx}",
                 ["description", "content", "snippet", "content"][idx]: "开学在三月"} for title in
                ["xy", "xz", "yz", "xy"][idx]]
        reply = {"results": hits}
        self.data({"web": reply} if not idx else reply)


def exercise(root, exe, server):
    host, phone = [Device(root / n, exe) for n in ("master", "mobile")]
    with contextlib.ExitStack() as stack:
        for device in (host, phone):
            stack.callback(device.stop)
            device.start()
        host.manage("host", name="主设备", ip="127.0.0.1")
        phone.pair(host, "手机")
        url = f"http://127.0.0.1:{server.server_port}"

        def configure(api, suffix, key, models=None):
            return host.api("configure", input={"service": {"name": api, "api": api,
                    "endpoint": url + suffix, "models": models or []}, "key": key})["id"]
        model = configure("deepseek", "", "d2", [{"id": "qa", "native_search": True}])
        ids = [configure("brave", "/res/v1", "b0"), configure("tavily", "/tavily", "t1"),
               configure("deepseek_search", "", "d2"), configure("searxng", "/meta", "")]
        choice = phone.api("overview")["defaults"]
        assert choice["service"] == model
        space = phone.api("create", kind="project", title="私人日程")["id"]

        def ask(web, sources=(), query=""):
            sent = phone.api("send", input={"request": str(uuid.uuid4()), "space": space, "text": private,
                            "choice": dict(choice, web=web, sources=list(sources)), "public_query": query})

            def answer():
                items = host.api("thread", id=space)["messages"]
                return next((m for m in items if m["id"] == sent["answer"] and
                            m["phase"] not in {"pending", "running"}), None)
            data = wait(answer)
            assert data["phase"] == "complete", data["details"]["error"]
            return data

        ask("off")
        assert not server.calls and not non_workspace_tools(server.questions[-1])
        ask("model")
        assert not server.calls and [tool["type"] for tool in non_workspace_tools(server.questions[-1])] == [
            "deepseek_web_search", "deepseek_read_url"]
        print("PASS: off sends no search and model-only declares just native web tools")
        answer = ask("multiple", ids[:3], terms)
        details = answer["details"]
        assert len(details["checks"]) == 3 and details["checks"][1]["error"]
        assert not details["checks"][0]["error"] and not details["checks"][2]["error"]
        assert len(details["citations"]) == 3 and "sensitive" not in json.dumps(details)
        assert "开学在三月" in json.dumps(server.questions[-1], ensure_ascii=False)
        print("PASS: three adapters run concurrently, timeout is visible, partial results reach model")
        model_requests = len(server.questions)

        def retry(d):
            try:
                d.api("retry_search", message=answer["id"], source=ids[1], attempt=0)
                return True
            except RuntimeError as e:
                assert "422" in str(e)
                return False
        with ThreadPoolExecutor(max_workers=2) as pool:
            assert sum(pool.map(retry, [phone, host])) == 1
        final = phone.api("thread", id=space)["messages"][-1]["details"]
        assert not any(item["error"] for item in final["checks"])
        assert len(server.questions) == model_requests
        assert len(final["citations"]) == 3 and all(len(item["via"]) == 2 for item in final["citations"])
        assert sorted(i for i, _ in server.calls) == [0, 1, 1, 2]
        print("PASS: concurrent retry is claimed once, no model replay, six hits yield three originals")
        ask("multiple", [model, ids[3]], terms)
        assert not non_workspace_tools(server.questions[-1])
        assert sorted(i for i, _ in server.calls) == [0, 1, 1, 2, 2, 3]
        assert all(guard for _, guard in server.calls)
        print("PASS: SearXNG form, shared DeepSeek credentials, no private context in public requests")


def non_workspace_tools(payload):
    allowed = {"list_files", "read_file", "find_in_files", "write_file", "edit_file", "read_work_file", "read_archive", "recall", "read_media", "open_page", "review_in_parallel", "find_work_files", "remove_work_file"}
    return [t for t in payload.get("tools", []) if t.get("type") != "function"
            or t.get("function", {}).get("name") not in allowed]


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("executable", type=Path)
    args = parser.parse_args()
    provider = base["ThreadingHTTPServer"](("127.0.0.1", 0), Search)
    provider.questions = []
    provider.calls = []
    provider.lock = threading.Lock()
    provider.three = threading.Barrier(3)
    threading.Thread(target=provider.serve_forever, daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="pa-search-") as temp:
            exercise(Path(temp), args.executable, provider)
    finally:
        provider.shutdown()
        provider.server_close()
