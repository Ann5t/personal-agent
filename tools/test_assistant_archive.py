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

    def test_summary_only_keeps_sources_and_scope_without_user_quotes_or_originals(self):
        src = self.base / "handoff.json"
        secret = "sk-" + "synthetic" * 4
        rows = [
            {"kind": "background", "id": "a", "text": "我喜欢蓝色。", "source": "旧助手推测"},
            {"kind": "project", "id": "a", "title": "同名项目", "text": "第一次测量", "source": "课堂笔记"},
            {"kind": "project", "id": "b", "title": "同名项目", "text": "另一个目标", "at": "2026-01-02"},
            {"kind": "task", "id": "t", "project": "b", "text": "等待复测", "source": "口头讨论"},
            {"kind": "source", "id": "s", "project": "a", "text": "未带原始报告。旧密钥" + secret + "已失效"},
        ]
        src.write_text(json.dumps(rows + rows[:1]), "utf-8-sig")
        pack(self.bundle, "助手", "家用", [], summary=src)
        report = inspect(self.bundle)
        self.assertIs(report["summary"], True)
        self.assertEqual(report["counts"], {"memory": 2, "project": 2, "task": 1})
        self.assertEqual(report["objects"], 0)
        self.assertEqual(report["omissions"]["duplicates"], 1)
        self.assertEqual(report["omissions"]["redacted_fields"], 1)
        self.assertNotIn(secret.encode(), self.bundle.read_bytes())
        records = self.rows()
        background, first, second, task, note = records
        self.assertTrue(all(r["role"] == "assistant" and r["state"] == "summary" for r in records))
        self.assertTrue(all("未核实" in r["text"] and "原件" in r["text"] for r in records))
        self.assertIn("旧助手推测", background["text"])
        self.assertIn("未知", background["at"])
        self.assertEqual(second["at"], "2026-01-02")
        self.assertNotEqual(first["id"], second["id"])
        self.assertEqual(task["project"], second["id"])
        self.assertEqual(note["project"], first["id"])
        self.assertIn("未完成", task["title"])
        self.assertIn("来源", note["title"])
        self.assertNotIn("project", background)
        self.assertNotIn("chat", task)
        src.write_text(json.dumps([dict(rows[0], text="更正为绿色")]), "utf8")
        self.bundle = self.base / "again.pah"
        pack(self.bundle, "助手", "家用", [], summary=src)
        self.assertEqual(self.rows()[0]["id"], background["id"])

    def test_summary_rejects_mixed_inputs_extra_authority_and_wrong_project(self):
        src = self.base / "handoff.json"
        row = {"kind": "task", "id": "t", "text": "复测"}
        for invalid in [[dict(row, role="user")], [dict(row, kind="file", path="original.pdf")],
                        [dict(row, command="run")], [dict(row, project="missing")],
                        [row, dict(row, text="不同的任务")]]:
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                src.write_text(json.dumps(invalid), "utf8")
                pack(self.bundle, "助手", "家用", [], summary=src)
            self.assertFalse(self.bundle.exists())
        src.write_text(json.dumps([row]), "utf8")
        conversation = self.base / "conversation.json"
        conversation.write_text(json.dumps({"id": "c", "messages": [{"role": "user", "text": "old"}]}), "utf8")
        for inputs, inventory, files in [([conversation], None, []), ([], src, []), ([], None, [("t", src)])]:
            with self.assertRaisesRegex(ValueError, "单独打包"):
                pack(self.bundle, "助手", "家用", inputs, inventory, files, summary=src)
            self.assertFalse(self.bundle.exists())

    def test_explicitly_missing_current_node_does_not_select_a_different_branch(self):
        src = self.base / "conversations.json"
        src.write_text(json.dumps({"id": "c", "current_node": "gone", "mapping": {
            "remaining": {"message": {"role": "user", "text": "other branch"}}}}), "utf8")
        pack(self.bundle, "助手", "家庭", [src])
        self.assertEqual(inspect(self.bundle)["omissions"]["unknown_branch"], 1)
        self.assertEqual([r["selected"] for r in self.rows() if r["kind"] == "message"], [False])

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
        self.assertTrue(all(r.get("full_chat") for r in rows if r["kind"] == "chat"))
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
