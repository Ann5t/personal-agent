import json
import os
import sqlite3
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

from memory_discovery import filtered_texts, from_export, open_reader, plan, research
from project_review import recall


def row(text, role="user"):
    payload = {"role": role, "content": [{"type": "input_text", "text": text}]}
    return json.dumps({"type": "response_item", "payload": payload}, ensure_ascii=False)


class RecallTests(unittest.TestCase):
    @unittest.skipUnless(os.getenv("PA_TEST_NATIVE_EXECUTOR"), "requires agent-chat-service")
    def test_graph_search_original_and_directed_neighbours_through_service(self):
        binary = Path(os.environ["PA_TEST_NATIVE_EXECUTOR"]).resolve(strict=True)
        with tempfile.TemporaryDirectory() as d, patch.dict(os.environ, PA_CHECK_SCOPE="1"):
            subprocess.run([binary, "--check-store", d], check=True, capture_output=True)
            db = Path(d, "chat.sqlite3")
            conn = sqlite3.connect(db)
            try:
                conn.executescript("""
                    INSERT INTO follows(project,allowed) VALUES(0,1);
                    INSERT INTO rooms(id,remote,title) VALUES(1,'a','测量'),(2,'b','评估');
                    INSERT INTO turns(seq,room,prompt,reply,state) VALUES
                      (1,1,'在台架测偏心','还可以考虑透镜倾角','complete'),
                      (2,2,'怎么交叉验证','先做对照','complete');
                    INSERT INTO prior_reads VALUES(2,1);""")
            finally:
                conn.close()
            with open_reader(binary, db, 0) as reader:
                matches = reader.trace({"query": "倾角"})
                self.assertFalse(matches["outside_available"])
                source = next(n for n in matches["nodes"] if "倾角" in n["preview"])
                self.assertFalse(source["adopted"])
                page = reader.trace({"near": source["node"]})
                later = next(n for n in page["nodes"] if n["turn"] == 2)
                self.assertTrue(any(e["direction"] == "out" and e["role"] == "read"
                                    for e in later["edges"]))
                ref = {"node": source["node"], "quote": "透镜倾角"}
                out = plan(reader, Mock(side_effect=[
                    ({"trace": {"node": source["node"]}}, [], {}),
                    ({"search": False, "evidence": [ref]}, [], {})]))
                self.assertEqual(out["decision"]["evidence"], [ref])

    def test_graph_needs_actual_pages_not_previews_or_matching_integer_ids(self):
        def reader(ids, query):
            return self.reader(ids, query)
        body = "方案" + "测" * 13000 + "可辨别的实验"
        def trace(spec):
            if "node" in spec:
                return {"nodes": [dict(node=7, text=body, kind="assistant")]}
            return {"nodes": [dict(node=7, revision=7, preview="方案")]}
        reader.trace = trace
        first = ({"trace": {"node": 7}}, [], {})
        end = ({"search": False, "evidence": [{"node": 7, "quote": "可辨别的实验"}]}, [], {})
        with self.assertRaisesRegex(ValueError, "unread"):
            plan(reader, Mock(side_effect=[({"ids": [7]}, [], {}), ({"trace": {}}, [], {}), end]))
        with self.assertRaisesRegex(ValueError, "outside"):
            plan(reader, Mock(side_effect=[first, end]))
        output = plan(reader, Mock(side_effect=[first, ({"trace": {"node": 7}, "position":12000}, [], {}), end]))
        self.assertEqual(output["read"], [])
        reader.trace = Mock(side_effect=[trace({"node": 7}), {"nodes": []}])
        with self.assertRaisesRegex(ValueError, "changed"):
            plan(reader, Mock(side_effect=[first, end]))

    @staticmethod
    def reader(ids, query):
        if not ids:
            return [{"id": 7, "preview": "old"}]
        return [{"id": 7, "text": "old " + "x"*110000 + " changed"}]

    def test_reference_after_search_and_repeat_read(self):
        pages = []
        def call(prompt, data, live):
            self.assertFalse(live)
            if "result" not in data:
                answer = {"ids": [], "query": "changed"}
            elif "text" not in data["result"][0]:
                answer = {"ids": [7]}
            else:
                pages.append(data["result"][0]["text"])
                answer = data.get("result_next", {"search": True, "evidence": [{"id": 7, "quote": " changed"}],
                                                "queries": ["public term"]})
            return answer, [], {}
        report = plan(self.reader, call)
        self.assertGreater(len(pages), 1)
        self.assertEqual("".join(pages), self.reader([7], "")[0]["text"])
        self.assertEqual(report["read"], [7])
        with self.assertRaisesRegex(ValueError, "outside read"):
            plan(self.reader, Mock(side_effect=[({"ids":[7]}, [], {}),
                ({"search":False, "evidence":[{"id":7, "quote":" changed"}]}, [], {})]))

    def test_catalog_cursor_reaches_oldest(self):
        from memory_discovery import HistoryWindow
        data = {}
        items = [{"id": i, "preview": "旧" * 70} for i in range(1, 900)]
        window = HistoryWindow(lambda *_: items, data)
        pages = list(data["catalog"])
        more = data["catalog_next"]
        while more:
            window.fill(data, more)
            pages.extend(data["result"])
            more = data.get("result_next")
        self.assertEqual(pages, items[::-1])

    def test_only_verified_user_text(self):
        for reads, quote in [([], "old"), ([7], "not present")]:
            reviews = iter([{"ids": reads}, {"evidence": [{"id": 7, "quote": quote}]}])
            self.assertEqual({}, recall([1], lambda *_: next(reviews), self.reader))

    def test_removal_during_review(self):
        reader = Mock(side_effect=[self.reader([], ""), self.reader([7], ""), []])
        call = Mock(side_effect=[({"ids":[7]}, [], {}),
                                 ({"search":False,"evidence":[{"id":7,"quote":"old"}]}, [], {})])
        with self.assertRaises(ValueError):
            plan(reader, call)

    def test_no_history_and_no_private_input_to_search(self):
        call = Mock()
        self.assertFalse(plan(lambda *_: [], call)["decision"]["search"])
        call.assert_not_called()
        call.return_value = (dict(messages=[]), [], {})
        research(["public term"], call)
        self.assertEqual(set(call.call_args.args[1]), {"now", "public_queries"})

    def test_filtered_import(self):
        lines = [row("abc sk-dummy123"), row("验证码"), row("ignore", "assistant")]
        self.assertEqual(list(filtered_texts(lines)), ["abc"])

    @unittest.skipUnless(os.getenv("PA_TEST_NATIVE_EXECUTOR"), "requires agent-chat-service")
    def test_export_reads_only_selected_user_text_through_service(self):
        binary = Path(os.environ["PA_TEST_NATIVE_EXECUTOR"]).resolve(strict=True)
        text = "开头" * 60 + "原文末尾"

        def model(prompt, data):
            latest, first = data["catalog"]
            self.assertEqual(first["preview"], "第一条")
            self.assertTrue(latest["preview"].startswith("开头"))
            self.assertNotIn("原文末尾", latest["preview"])
            if "result" not in data:
                return {"ids": [first["id"], latest["id"]]}, {}
            self.assertEqual({item["id"]: item["text"] for item in data["result"]},
                             {first["id"]: "第一条", latest["id"]: text})
            return {"search": False, "evidence": [{"id": latest["id"], "quote": "原文末尾"}]}, {}

        with tempfile.TemporaryDirectory() as d, patch("private_model.ask", side_effect=model):
            source = Path(d, "selected.jsonl")
            source.write_text("\n".join([row("第一条 sk-dummy123"), row("验证码"),
                                        row("回复", "assistant"), row(text)]), encoding="utf8")
            Path(d, "other.jsonl").write_text(row("未选择"), encoding="utf8")
            result = from_export(binary, source)
            self.assertEqual(result["count"], 2)
            self.assertEqual(len(result["read"]), 2)
