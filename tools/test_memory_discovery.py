import json
import sqlite3
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock

from memory_discovery import plan, research, snapshot
from project_review import recall


class RecallTests(unittest.TestCase):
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
        def row(text, role="user"):
            return json.dumps({"type":"response_item","payload":{"role":role,
                "content":[{"type":"input_text","text":text}]}})
        with tempfile.TemporaryDirectory() as d:
            path = Path(d, "test.db")
            snapshot([row("abc sk-dummy123"), row("验证码"), row("ignore","assistant")], path)
            db = sqlite3.connect(path)
            self.assertEqual(db.execute("SELECT prompt FROM turns").fetchall(), [("abc",)])
            db.close()
