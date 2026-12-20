from datetime import datetime
import json
import tempfile
from pathlib import Path
import unittest
from unittest.mock import Mock

from explore import run_due, wake


class DiscoveryTest(unittest.TestCase):
    now = datetime.fromisoformat("2026-12-16T12:00:00+08:00")
    plan = dict(search=False, next="2026-12-18T10:00:00+08:00", follow="wait")

    def test_wait_is_respected(self):
        with tempfile.TemporaryDirectory() as path:
            context = Path(path, "input")
            context.write_text("[]")
            state = Path(path, "output")
            call = Mock(return_value=(self.plan, [], {}))
            self.assertTrue(run_due(context, state, self.now, call))
            self.assertFalse(run_due(context, state, self.now, call))
            self.assertEqual(call.call_count, 1)
            self.assertFalse(call.call_args.args[-1])

    def test_no_web_evidence_stays_silent(self):
        call = Mock(side_effect=[(dict(self.plan, search=True, queries=["public"]), [], {}),
                                  (dict(self.plan, messages=[{"text":"guess"}]), [], {})])
        self.assertFalse(wake([], self.now, call)["messages"])
        self.assertTrue(call.call_args.args[-1])

    def test_only_new_sourced_candidates(self):
        message = dict(text="update", urls=["https://example.org/notice"])
        plan = dict(self.plan, search=True, queries=["public"])
        report = dict(self.plan, messages=[message, message, dict(text="unsupported", urls=[])])
        call = Mock(side_effect=[(plan, [], {}), (report, [{"type":"search"}], {})])
        with tempfile.TemporaryDirectory() as path:
            context = Path(path, "input")
            context.write_text("[]")
            state = Path(path, "output")
            run_due(context, state, self.now, call)
            self.assertEqual(json.loads(state.read_text())["messages"], [message])

    def test_next_check_gets_context_and_suppresses_exact_repeat(self):
        message = dict(text="same", urls=["https://example.org/1"])
        plan = dict(self.plan, search=True, queries=["public"])
        report = dict(self.plan, messages=[message])
        call = Mock(side_effect=[(plan, [], {}), (report, [{"type":"search"}], {})])
        with tempfile.TemporaryDirectory() as path:
            context = Path(path, "input")
            context.write_text("[]")
            state = Path(path, "output")
            state.write_text(json.dumps({"next": self.now.isoformat(),
                                         "history": [{"candidates": ["same"]}]}))
            run_due(context, state, self.now, call)
            self.assertEqual(json.loads(state.read_text())["messages"], [])
            self.assertTrue(call.call_args_list[0].args[1]["context"]["previous_checks"])
            self.assertNotIn("context", call.call_args.args[1])
            self.assertNotIn("same", str(call.call_args.args[1]))

    def test_search_does_not_get_history_or_plan_in_term_mode(self):
        plan = dict(self.plan, search=True, reason="local", queries=["public"])
        call = Mock(side_effect=[(plan, [], {}), (dict(self.plan, messages=[]), [], {})])
        wake({"terms":{"private":2}}, self.now, call, terms_only=True)
        self.assertEqual(call.call_args.args[1], {"now": self.now.isoformat(), "public_queries": ["public"]})

    def test_past_time_rejected(self):
        with self.assertRaises(ValueError):
            wake([], self.now, Mock(return_value=(dict(self.plan, next=self.now.isoformat()), [], {})))

    def test_only_disclose_domain_after_planning(self):
        with tempfile.TemporaryDirectory() as path:
            context, state = Path(path, "input"), Path(path, "output")
            context.write_text("[]")
            url = "https://news.example.org/entry?id=23"
            plan = dict(self.plan, search=True, queries=["new direction"])
            call = Mock(side_effect=[
                (plan, [], {}),
                (dict(self.plan, messages=[], reusable=[url]), [dict(type="open_page", url=url)], {}),
                (plan, [], {}),
                (dict(self.plan, messages=[], recall_sources=True), [dict(type="search")], {}),
                (dict(self.plan, next="2026-12-19T10:00:00+08:00", messages=[]), [], {}),
            ])
            run_due(context, state, self.now, call, terms_only=True)
            run_due(context, state, datetime.fromisoformat(plan["next"]), call, terms_only=True)
            self.assertNotIn("news.example.org", str(call.call_args_list[2:4]))
            self.assertEqual(call.call_args.args[1]["source_hints"], ["news.example.org"])
            self.assertNotIn(url, str(call.call_args.args[1]))
            self.assertIn("news.example.org", json.loads(state.read_text())["sources"])
