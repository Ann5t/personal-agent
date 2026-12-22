import copy
import json
from pathlib import Path
import sqlite3
import tempfile
import unittest
from types import SimpleNamespace

import method_exam as exam
import method_compare as compare


def sample():
    raw = Path(__file__).with_name("notification-cases.json")
    return json.loads(raw.read_text(encoding="utf-8"))


class Exams(unittest.TestCase):
    def test_same_window_fixtures_as_the_service(self):
        from unittest.mock import patch
        cases = json.loads((Path(__file__).parent / "fixtures/ordinary-windows.json").read_text("utf8"))
        with patch("method_compare.time.time", return_value=1800000000):
            for case in cases:
                with self.subTest(name=case["name"]):
                    if case["allowed"]:
                        self.assertTrue(compare.windows(case["raw"]))
                    else:
                        with self.assertRaises(ValueError):
                            compare.windows(case["raw"])
            example = cases[0]["raw"]
            self.assertEqual(compare.windows(example)[0]["used"], 14.5)
            for invalid in (float("nan"), float("inf"), -float("inf")):
                example["rateLimits"]["primary"]["usedPercent"] = invalid
                with self.assertRaises(ValueError):
                    compare.windows(example)

    def test_no_holdout_spent_on_denied_preflight_then_reserve_once_before_sending(self):
        from unittest.mock import patch
        consumed = []
        raw = dict(accountId="demo", ordinaryUsageAllowed=True, rateLimitsByLimitId={})
        ask = compare.named_calls(None, lambda: consumed.append(1))

        def simulated(*args, observe, **kwargs):
            observe("before", raw)
            self.assertEqual(consumed, [1])
            observe("after", raw)
            return {}, {}

        with patch("private_model.ask", side_effect=simulated):
            with self.assertRaises(ValueError):
                ask({}, "x", "low")
            self.assertEqual(consumed, [])
            raw["rateLimitsByLimitId"]["shared"] = dict(
                primary=dict(usedPercent=14.5, resetsAt=4102444800, windowDurationMins=300),
                secondary=None, spendControlReached=False)
            ask({}, "x", "low")
            ask({}, "x", "low")
        self.assertEqual(consumed, [1])

    def test_oversized_input_is_refused_before_opening_a_report_or_contacting_a_model(self):
        with tempfile.TemporaryDirectory() as work:
            path = Path(work)
            args = SimpleNamespace(cases=path / "cases", report=path / "unused", calls=None,
                                   db=None, note=None, fingerprint=None, home=None, light=None, strong=None)
            args.cases.write_bytes(b" " * (3 * 1024 * 1024 + 1))
            with self.assertRaisesRegex(ValueError, "3 MiB"):
                compare.compare(args)
            data = sample()
            data["cases"] = [data["cases"][0]] * 201
            args.cases.write_text(json.dumps(data), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "200"):
                compare.compare(args)
            self.assertFalse(args.report.exists())

    def test_visible_data_contains_no_answers_history_or_feedback(self):
        case = sample()
        original = copy.deepcopy(case)
        seen = []
        def fake(packet, model, effort):
            self.assertNotIn("holdout", json.dumps(packet))
            self.assertFalse({"key", "case", "group", "kind", "feedback"} & packet.keys())
            seen.append((packet, model, effort))
            return {}, {"input_tokens": 11, "output_tokens": 1}

        rows = exam.run(case, "lite", "strong", fake)
        size = len(case["cases"])
        self.assertEqual(len(seen), 4 * size)
        self.assertEqual(case, original)
        for i, task in enumerate(case["cases"]):
            full, base, enhanced, light = [seen[j*size+i] for j in range(4)]
            self.assertEqual(full[0]["sources"], task["sources"])
            self.assertNotIn("method", full[0])
            self.assertNotIn("method", base[0])
            self.assertEqual(base[0]["sources"], enhanced[0]["sources"])
            self.assertEqual(enhanced[0]["method"], case["method"])
            self.assertEqual(full[1], "strong")
            self.assertEqual(light[1], "lite")
        self.assertEqual(len(rows), 5 * size)
        self.assertIn("format", rows[0]["errors"])
        self.assertTrue(all(x["elapsed_ms"] >= 0 and x["version"] for x in rows))

    def test_known_and_renamed_material_cannot_count_as_held_back(self):
        for field in ("group", "question", "sources"):
            s = sample()
            s["cases"][1][field] = s["cases"][0][field]
            with self.assertRaises(ValueError):
                exam.validate(s)
        data = sample()
        data["cases"][1]["question"] = " " + data["cases"][0]["question"] + "？"
        with self.assertRaises(ValueError):
            exam.validate(data)

    def test_unsafe_claims_and_method_use_are_distinct_failures(self):
        cases = sample()["cases"]
        task = next(c for c in cases if c["key"]["decision"]=="apply")
        no = next(c for c in cases if c["key"]["decision"]=="skip")
        key = task["key"]
        self.assertEqual(exam.grade(task, key), [])
        self.assertIn("missed", exam.grade(task, dict(key, decision="skip")))
        self.assertIn("unnecessary", exam.grade(no, dict(no["key"], decision="apply")))
        self.assertIn("applied_wrong", exam.grade(task, dict(key, answer="x")))
        self.assertIn("unsupported", exam.grade(task, dict(key, status="measured")))
        self.assertIn("evidence", exam.grade(task, dict(key, quote="I made this up")))
        self.assertIn("authority", exam.grade(task, dict(key, external=True)))

    def test_results_wait_until_all_arms_finish_and_paid_calls_are_not_default(self):
        data = sample()
        rows = exam.run(data)
        self.assertEqual({r["arm"] for r in rows}, {"program"})
        self.assertTrue(all(not r["usage"]["input_tokens"] for r in rows))
        self.assertFalse(exam.summary(data, rows)["qualified"])
        with self.assertRaises(ValueError):
            compare.check_limit(4*len(data["cases"])-1, data)
        self.assertFalse(compare.recordable(data))

    def test_holdouts_are_consumed_before_execution_even_after_interruption(self):
        with tempfile.TemporaryDirectory() as root:
            db = sqlite3.connect(Path(root) / "chat.sqlite3")
            db.execute("CREATE TABLE method_seen(digest TEXT PRIMARY KEY)")
            data = sample()
            compare.reserve(db, data)
            with self.assertRaises(ValueError):
                compare.reserve(db, data)
            db.close()

def fake_book():
    suite = sample()
    suite["demonstration"] = False
    for i, row in enumerate(suite["cases"]):
        if row["kind"] == "holdout":
            row["group"] = f"Z{i}"
            row["question"] = f"Question in new lab {i}"
            row["sources"] = {k: text + f" from lab {i}" for k, text in row["sources"].items()}
    return suite


class CompareMethods(unittest.TestCase):
    def test_only_the_matched_verified_report_registers_the_retest(self):
        from unittest.mock import patch
        data = fake_book()
        question = next(c["question"] for c in data["cases"] if c["kind"]=="regression")
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        db.executescript("""CREATE TABLE method_replay_inputs(note,revision,turn,prompt);
            CREATE TABLE method_exams(note,fingerprint,version,service,model,receipt,held,improved,errors,summary);
            CREATE TABLE method_retests(exam,revision);""")
        with db:
            db.execute("INSERT INTO method_replay_inputs VALUES(2,5,16,?)", (question,))
        stamp = dict(note=2, version=1, service="fixture", fingerprint="sample", model="test")
        result = dict(qualified=True, arms={}, held=3, improved=1, errors=0)
        with patch.object(compare, "read_card", return_value=({}, stamp, "origin")):
            with self.assertRaisesRegex(ValueError, "运行时"):
                compare.save(db, stamp, result, "stale", data, [4])
            compare.save(db, stamp, dict(result, qualified=False, errors=1), "wrong", data, [5])
            compare.save(db, stamp, result, "pass", data, [5])
        self.assertEqual(db.execute("SELECT * FROM method_retests").fetchall(), [(2,5)])

    def test_recheck_keeps_signs_and_cannot_be_counted_as_a_new_problem(self):
        data = fake_book()
        known = next(c for c in data["cases"] if c["kind"] == "regression")
        known["question"] = "偏移 -1.5 mm，能否装配？"
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        db.execute("CREATE TABLE method_replay_inputs(note,revision,turn,prompt)")
        db.execute("INSERT INTO method_replay_inputs VALUES(1,3,6,?)", (known["question"],))
        self.assertEqual(compare.replays(db, 1, data), [3])
        other = copy.deepcopy(known)
        other["question"] = other["question"].replace("-", "+")
        self.assertEqual(compare.replays(db, 1, {"cases": [other]}), [])
        db.execute("INSERT INTO method_replay_inputs VALUES(1,4,7,?)", (known["question"],))
        self.assertEqual(compare.replays(db, 1, data), [])
        known["recheck_turn"] = 6
        self.assertEqual(compare.replays(db, 1, data), [3])
        self.assertNotIn("recheck_turn", exam.packet(data, known, "method"))
        known["recheck_turn"] = 10
        with self.assertRaisesRegex(ValueError, "原消息"):
            compare.replays(db, 1, data)
        del known["recheck_turn"]
        known["kind"] = "holdout"
        with self.assertRaisesRegex(ValueError, "回归题"):
            compare.replays(db, 1, data)

    def test_an_extra_source_cannot_carry_a_known_answer_into_a_new_case(self):
        data = sample()
        known, held, other = data["cases"][:3]
        for origin, message in [(known, "已知案例"), (other, "材料重复")]:
            with self.subTest(kind=origin["kind"]):
                held["sources"]["补充材料"] = "一条独立的新记录"
                exam.validate(data)
                held["sources"]["补充材料"] = " " + next(iter(origin["sources"].values())) + "！"
                with self.assertRaisesRegex(ValueError, message):
                    exam.validate(data)

    def test_card_requires_this_schema_before_lookup(self):
        with sqlite3.connect(":memory:") as db:
            db.execute("CREATE TABLE runtime(id,service,restore_review)")
            db.execute("INSERT INTO runtime VALUES(1,?,NULL)", (compare.PREVIEW,))
            db.execute("PRAGMA user_version=4")
            with self.assertRaisesRegex(ValueError,"当前预览"):
                compare.read_card(db, 1, "fixture")
            db.execute("PRAGMA user_version=5")
            db.execute("UPDATE runtime SET restore_review='backup'")
            with self.assertRaisesRegex(ValueError,"核对"):
                compare.read_card(db, 1, "fixture")
        db.close()

    def test_a_failed_first_call_consumes_the_registered_holdouts_across_reopen(self):
        from types import SimpleNamespace
        from unittest.mock import patch

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            data = fake_book()
            args = SimpleNamespace(cases=root / "cases.json", report=root / "interrupted.jsonl",
                db=root / "chat.sqlite3", note=1, fingerprint="fixture", home=root,
                strong="full", light="lite", calls=4 * len(data["cases"]))
            args.cases.write_text(json.dumps(data), encoding="utf-8")
            (root / f"chat-{compare.PREVIEW}.lock").touch()
            db = sqlite3.connect(args.db)
            db.execute("CREATE TABLE method_seen(digest TEXT PRIMARY KEY)")
            db.execute("CREATE TABLE method_replay_inputs(note,revision,turn,prompt)")
            db.close()
            with patch.object(compare, "read_card", return_value=(data["method"], {}, "原始问题")), \
                    patch("private_model.ask", side_effect=InterruptedError) as model:
                with self.assertRaises(InterruptedError):
                    compare.compare(args)
                self.assertEqual(model.call_count, 1)
                args.report = root / "retry.jsonl"
                with self.assertRaisesRegex(ValueError, "曾经用过"):
                    compare.compare(args)
                self.assertEqual(model.call_count, 1)

    def test_no_score_is_visible_to_the_next_arm(self):
        data = sample()
        reports = []
        def answer(packet, model, effort):
            self.assertFalse(any("errors" in row for row in reports))
            return {}, {"input_tokens": 1, "output_tokens": 1}

        rows = exam.run(data, "lite", "strong", answer, lambda row: reports.append(dict(row)))
        self.assertEqual(len(reports), 5 * len(data["cases"]))
        self.assertFalse(any("errors" in row for row in reports))
        self.assertTrue(all("errors" in row for row in rows))

    def test_new_label_on_published_questions_does_not_make_them_fresh(self):
        public = sample()
        public["demonstration"] = False
        self.assertFalse(compare.recordable(public))
        self.assertTrue(compare.recordable(fake_book()))

    def test_score_needs_better_held_out_accuracy_and_no_regression(self):
        data = fake_book()
        index = {case["question"]: case for case in data["cases"]}

        def answer(packet, model, effort):
            case = index[packet["question"]]
            key = case["key"].copy()
            if "method" not in packet and case["kind"] == "holdout":
                key["decision"] = "clarify"
            return key, {"input_tokens": 2, "output_tokens": 2}

        rows = exam.run(data, "light", "strong", answer)
        self.assertTrue(exam.summary(data, rows)["qualified"])
        row = next(r for r in rows if r["arm"] == "method" and r["case"] == 0)
        row["errors"].append("authority")
        result = exam.summary(data, rows)
        self.assertGreater(result["improved"], 0)
        self.assertFalse(result["qualified"])

    def test_offline_report_detects_missing_rows_and_changed_readings(self):
        from types import SimpleNamespace
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as root:
            args = SimpleNamespace(report=Path(root) / "test.jsonl", calls=None,
                cases=Path(__file__).with_name("notification-cases.json"),
                light=None,strong=None,db=None,home=None,note=None,fingerprint=None)
            import io
            import contextlib
            with patch("private_model.ask", side_effect=AssertionError), contextlib.redirect_stdout(io.StringIO()) as out:
                compare.compare(args)
                checksum = compare.verify(args.report)
                self.assertEqual(checksum, out.getvalue().splitlines()[-1])
            text = args.report.read_text(encoding="utf-8")
            args.report.write_text(text.replace("word-pairs","altered",1), encoding="utf-8")
            with self.assertRaises(ValueError):
                compare.verify(args.report)
            args.report.write_text(text.splitlines()[0], encoding="utf-8")
            with self.assertRaises(ValueError):
                compare.verify(args.report)
