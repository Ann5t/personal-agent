import json
import unittest
from unittest.mock import patch

from private_model import turn


class Transport:
    def __init__(self, compatible=True, ephemeral=True):
        self.sent = []
        self.rows = iter([
            dict(id=1, result={}),
            (dict(id=2, error=dict(code=-32600, message="isolated dynamic tools require explicit baseInstructions and developerInstructions"))
             if compatible else dict(id=2, result={"thread": {"id": "legacy"}})),
            dict(id=3, result={"account": {"type": "chatgpt"}}),
            dict(id=4, result={"thread": {"id": "a", "ephemeral": ephemeral}, "model": "gpt-6.3-astra"}),
            dict(id=5, result={"turn": {"id": "b"}}),
            dict(method="item/agentMessage/delta", params=dict(threadId="other", turnId="b", delta="foreign")),
            dict(method="item/agentMessage/delta", params=dict(threadId="a", turnId="b", delta="wrong")),
            dict(method="thread/tokenUsage/updated", params=dict(threadId="a", turnId="b", tokenUsage={"last": {"inputTokens": 14, "outputTokens": 1}})),
            dict(method="item/completed", params=dict(threadId="a", turnId="b", item={"type": "agentMessage", "text": "[]"})),
            dict(method="turn/completed", params=dict(threadId="a", turn={"id": "b", "status": "completed"})),
        ])


class IsolatedInput(unittest.TestCase):
    def test_rejects_legacy_or_disk_thread_before_any_user_bytes(self):
        for stub in (Transport(False), Transport(True, False)):
            with self.assertRaises(ValueError):
                turn(stub.sent.append, stub.rows.__next__, "MANUSCRIPT")
            self.assertNotIn("MANUSCRIPT", json.dumps(stub.sent))

    def test_private_input_uses_an_empty_tool_set_and_preserves_usage(self):
        stub = Transport()
        result, usage = turn(stub.sent.append, stub.rows.__next__, "MANUSCRIPT")
        self.assertEqual(result, [])
        self.assertEqual(usage, dict(input_tokens=14, output_tokens=1))
        self.assertNotIn("MANUSCRIPT", json.dumps(stub.sent[:-1]))
        self.assertIn("MANUSCRIPT", json.dumps(stub.sent[-1]))
        task = stub.sent[-2]["params"]
        self.assertTrue(task["isolatedDynamicTools"] and task["ephemeral"])
        self.assertEqual(task["config"]["web_search"], "disabled")
        self.assertEqual(task["dynamicTools"], [])

    def test_comparison_records_both_snapshots_and_can_reject_before_content(self):
        for deny in (True, False):
            stub = Transport()
            rows = list(stub.rows)
            rows.insert(3, dict(id=6, result={"ok": not deny}))
            rows[4]["result"]["model"] = "test-small"
            rows.append(dict(id=7, result={"ok": True}))
            observations = []

            def check(phase, data):
                observations.append(phase)
                if not data["ok"]:
                    raise ValueError("blocked")

            def run():
                return turn(stub.sent.append, iter(rows).__next__, "MANUSCRIPT",
                            effort="high", model="test-small", observe=check)

            if deny:
                with self.assertRaises(ValueError):
                    run()
                self.assertEqual(observations, ["before"])
                self.assertNotIn("MANUSCRIPT", json.dumps(stub.sent))
            else:
                result, _ = run()
                self.assertEqual(result, [])
                self.assertEqual(observations, ["before", "after"])
                self.assertEqual(stub.sent[-2]["params"]["effort"], "high")
                self.assertEqual(stub.sent[-3]["params"]["model"], "test-small")

    def test_analysis_cannot_start_a_native_search(self):
        import explore
        with patch("private_model.ask", return_value=({}, {})) as model:
            with self.assertRaises(ValueError):
                explore.ask("study", {"public_queries": ["private"]}, True)
            model.assert_not_called()
