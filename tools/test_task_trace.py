"""Diagnostics are local, explicitly combined and restricted to known fields."""
import json
from pathlib import Path
import tempfile
import unittest

from task_trace import logs, report

TAG = "0123456789abcdef"
PRIVATE = "PrivateDiagnosticSentinel"


class DiagnosticTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.service = self.root / "data/events.jsonl"
        self.service.parent.mkdir()
        self.client = self.root / "client.jsonl"
        self.worker = self.root / "worker.jsonl"

    @staticmethod
    def add(path, event, tag=TAG, **fields):
        with path.open("a", encoding="utf-8") as f:
            f.write(json.dumps(dict(trace=tag, event=event, **fields)) + "\n")

    def test_association_across_roles_and_rotation(self):
        add = self.add
        add(self.client, "accepted", ms=28, version="0.1.0", os="windows")
        add(self.service.with_suffix(".previous"), "start", ms=0)
        add(self.service.with_suffix(".previous"), "web", ms=20)
        add(self.service, "dispatched", process_rss_kib=4000)
        add(self.service, "usage_snapshot", tokens=500)
        add(self.service, "retry", ms=105)
        add(self.service, "reply", ms=200)
        add(self.service, "reply", ms=400)
        add(self.service, "last_call", tokens=325)
        add(self.service, "usage_snapshot", tokens=710)
        add(self.service, "complete", ms=625)
        add(self.service, "failed", tag="fedcba9876543210", ms=962)
        add(self.worker, "executor_finished", ms=117)
        add(self.worker, "executor_sent", ms=193)
        result = report(logs(self.root, [self.client, self.worker, self.service]), TAG)
        for line in ["Windows 0.1.0", "等待 28 ms", "首次输出 200 ms", "任务耗时 625 ms",
                     "隔离执行用时 117 ms", "派发计算 1 次", "搜索 1 次", "重试 1 次",
                     "4,000 KiB", "最近一次模型调用 325 token", "会话累计快照 710 token"]:
            self.assertIn(line, result)
        for wrong in ["1,210 token", "962 ms", "未完成\n"]:
            self.assertNotIn(wrong, result)

    def test_task_subtotal_does_not_add_snapshots_or_guess_from_old_logs(self):
        self.add(self.service, "last_call", tokens=180)
        self.add(self.service, "usage_snapshot", tokens=1410)
        self.assertIn("本次任务用量未知", report(logs(self.root, []), TAG))
        for n in (130, 310, 310):
            self.add(self.service, "task_usage", tokens=n)
        self.assertIn("本次任务 310 token", report(logs(self.root, []), TAG))
        self.add(self.service, "task_usage_partial", tokens=325)
        self.assertIn("本次任务 325 token（记录不全）", report(logs(self.root, []), TAG))

    def test_no_paths_identifiers_or_free_text_even_in_malformed_logs(self):
        self.add(self.service, "login_required", text=PRIVATE, version=PRIVATE, os=[PRIVATE])
        self.add(self.service, PRIVATE)
        self.add(self.service, "failed", ms=PRIVATE, error=PRIVATE)
        self.add(self.service, "web", tag=PRIVATE)
        self.add(self.service, "usage_snapshot", tokens=True)
        with self.service.open("ab") as f:
            f.write(b'[]\n"str"\n\xff\n{"trace":\n')
        self.add(self.worker, "executor_error", text=PRIVATE)
        clean = list(logs(self.root, []))
        result = report(clean, TAG)
        self.assertNotIn(PRIVATE, str(clean))
        self.assertNotIn(PRIVATE, result)
        self.assertIn("请检查登录", result)
        self.assertIn("任务耗时 未知", result)
        self.assertIn("计算端  未提供记录", result)
        self.assertIn("搜索 0 次", result)
        for bad in (PRIVATE, "0"*16):
            with self.assertRaises(ValueError) as error:
                report(clean, bad)
            self.assertNotIn(PRIVATE, str(error.exception))

    def test_reply_completion_and_result_confirmation_are_independent(self):
        self.add(self.service, "dispatched")
        self.add(self.service, "compute_unconfirmed")
        self.add(self.service, "complete", ms=810)
        result = report(logs(self.root, []), TAG)
        self.assertIn("回复已完成", result)
        self.assertIn("计算结果未确认", result)
        self.assertNotIn("计算结果已确认", result)
        self.assertNotIn("缺少主服务结果记录", result)
        # Another step may succeed in the same turn. Neither observation erases the other.
        self.add(self.service, "computed")
        mixed = report(logs(self.root, []), TAG)
        self.assertIn("计算结果已确认", mixed)
        self.assertIn("计算结果未确认", mixed)

    def test_sent_by_executor_or_missing_logs_cannot_confirm_a_result(self):
        self.add(self.worker, "executor_sent")
        for event in (None, "dispatched", "complete", "compute_read"):
            if event:
                self.add(self.service, event)
            result = report(logs(self.root, [self.worker]), TAG)
            self.assertIn("计算结果未知", result)
            self.assertIn("缺少主服务结果记录", result)
            self.assertNotIn("计算结果未确认", result)
            self.assertNotIn("计算结果已确认", result)

    def test_result_can_succeed_even_when_reply_fails(self):
        self.add(self.service, "computed")
        self.add(self.service, "failed")
        result = report(logs(self.root, []), TAG)
        self.assertIn("计算结果已确认", result)
        self.assertIn("回复未完成", result)
        self.assertNotIn("计算结果未确认", result)

    def test_plain_chat_does_not_imply_a_computation(self):
        self.add(self.service, "complete")
        self.assertNotIn("计算结果", report(logs(self.root, []), TAG))

    def test_client_confirmation_does_not_prove_completion(self):
        self.add(self.client, "accepted", ms=0)
        self.add(self.worker, "executor_incomplete")
        result = report(logs(self.root, [self.client, self.worker]), TAG)
        self.assertIn("等待 0 ms", result)
        self.assertIn("主服务  未提供记录", result)
        self.assertIn("通信未完成 1 次", result)
        self.assertNotIn("已完成", result)


if __name__ == "__main__":
    unittest.main()
