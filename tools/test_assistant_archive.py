import json
from pathlib import Path
import tempfile
import unittest
from zipfile import ZipFile

from assistant_archive import pack, inspect, review


class ArchiveTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.base = Path(folder.name)
        self.bundle = self.base / "archive.pah"

    def rows(self):
        with ZipFile(self.bundle) as z:
            return [json.loads(s) for s in z.read("records.jsonl").splitlines()]

    def test_parallel_branches_and_archived_deepseek_keep_visible_content(self):
        def row(parent, role, value):
            return {"parent": parent, "message": {"author": {"role": role}, "content": {"parts": [value]}}}
        tree = {"id": "c", "title": "题目", "current_node": "b", "is_archived": True, "mapping": {
            "b": row("a", "assistant", "second"), "a": row(None, "user", "hello"),
            "c": row("a", "assistant", "first"), "internal": row(None, "system", "HIDDEN_SYSTEM")}}
        deep = {"id": "d", "mapping": {"root": {"message": None}, "2": {"parent": "root", "message": {
            "fragments": [{"type": k, "content": v} for k, v in
                          [("REQUEST", "q"), ("THINK", "HIDDEN_REASONING"), ("RESPONSE", "r")]]}}}}
        src = self.base / "conversations.zip"
        with ZipFile(src, "w") as z:
            z.writestr("conversations.json", json.dumps([tree, deep]))
            z.writestr("other/data.txt", "HIDDEN_FILE")
        pack(self.bundle, "助手", "家庭", [src, src])
        self.assertEqual(inspect(self.bundle)["counts"], {"chat": 2, "message": 5})
        self.assertNotIn(b"HIDDEN", self.bundle.read_bytes())
        rows = self.rows()
        self.assertEqual(rows[0]["state"], "archived")
        self.assertEqual([r["text"] for r in rows if r.get("selected")], ["hello", "second", "q", "r"])
        self.assertEqual(rows[2]["parent"], "a")
        with self.assertRaises(ValueError):
            pack(self.bundle, "助手", "家庭", [src])

    def test_visible_rollout_redaction_and_explicit_attachments(self):
        key = "sk-" + "synthetic" * 4
        src = self.base / "sample.jsonl"
        rows = [{"type": "session_meta", "payload": {"id": "c", "cwd": "DO_NOT_EXPORT"}},
                {"type": "response_item", "payload": {"text": "DO_NOT_EXPORT"}},
                {"type": "event_msg", "payload": {"type": "user_message", "message": "hello " + key}},
                {"type": "event_msg", "payload": {"type": "agent_message", "message": "ok"}}]
        src.write_text("\n".join(json.dumps(row) for row in rows), "utf8")
        meta = self.base / "inventory.json"
        meta.write_text(json.dumps([{"kind": "file", "id": "a", "title": "one", "project": "p1"},
                                    {"kind": "file", "id": "b", "title": "two", "project": "p2"},
                                    {"kind": "file", "id": "c", "path": "DO_NOT_EXPORT"},
                                    {"kind": "setting", "id": "z", "text": "password=SECRET_VALUE"}]), "utf8")
        item = self.base / "patch.diff"
        item.write_text("local change", "utf8")
        pack(self.bundle, "Codex", "home", [src], meta, [("a", item), ("b", item)])
        report = inspect(self.bundle)
        self.assertEqual(report["objects"], 1)
        self.assertEqual(report["omissions"]["missing_files"], 1)
        report = self.base / "review.txt"
        review(self.bundle, report)
        self.assertIn("已隐去", report.read_text("utf8"))
        self.assertNotIn("local change", report.read_text("utf8"))
        with self.assertRaises(ValueError):
            review(self.bundle, report)
        for word in ("DO_NOT_EXPORT", key, "SECRET_VALUE"):
            self.assertNotIn(word, report.read_text("utf8"))
            self.assertNotIn(word.encode(), self.bundle.read_bytes())
        self.assertEqual([r["project"] for r in self.rows() if r.get("digest")], ["p1", "p2"])

    def test_harness_only_root_human_messages_and_final_assistant_text(self):
        src = self.base / "export.zip"
        events = [{"type": "session", "id": "session-id", "version": 4, "cwd": "OMIT_ROOT"},
                  {"type": "turn/start"}, {"type": "session/title", "data": {"title": "题目"}},
                  {"type": "user/message", "surfaceOp": "append", "seq": 3, "data": {
                      "source": {"kind": "user"}, "content": [{"type": "text", "text": "question"}]}},
                  {"type": "assistant/message", "surfaceOp": "append", "seq": 4, "data": {
                      "message": {"content": [{"type": "text", "text": "OMIT_TOOL"},
                                               {"type": "tool-call", "arguments": "OMIT_ARGS"}]}}},
                  {"type": "assistant/message", "surfaceOp": "append", "seq": 5, "data": {
                      "message": {"content": [{"type": "reasoning", "text": "OMIT_INTERNAL"},
                                               {"type": "text", "text": "answer"}]}}},
                  {"type": "turn/end"}]
        with ZipFile(src, "w") as z:
            z.writestr("session.v4.jsonl", "\n".join(map(json.dumps, events)))
            z.writestr("subagents/s/session.v4.jsonl", "OMIT_CHILD")
        pack(self.bundle, "Harness", "home", [src])
        self.assertNotIn(b"OMIT", self.bundle.read_bytes())
        self.assertEqual([r["text"] for r in self.rows() if r["kind"] == "message"], ["question", "answer"])
        self.assertEqual(inspect(self.bundle)["counts"], {"message": 2, "chat": 1})

    def test_deny_credentials_invalid_branch_and_malformed_files(self):
        src = self.base / "auth.json"
        src.write_text("[]")
        with self.assertRaises(ValueError):
            pack(self.bundle, "a", "b", [src])
        src = self.base / "safe.json"
        src.write_text(json.dumps([{"id": "c", "mapping": {"bad": {"parent": "bad"}}}]))
        with self.assertRaises(ValueError):
            pack(self.bundle, "a", "b", [src])
        self.assertFalse(self.bundle.exists())
