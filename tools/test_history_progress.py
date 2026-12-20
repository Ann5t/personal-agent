"""An unproductive model must yield. New pages and genuine rereads still work."""
import unittest

from memory_discovery import HistoryWindow, assert_source, plan
from notification_review import review
from project_review import recall


def reader(ids, query):
    if ids:
        return [dict(id=i, text="第%d册" % i + "甲" * 65000 + "最后一页") for i in ids if i in (1, 2)]
    return [dict(id=i, preview="第%d册" % i) for i in (1, 2)] if query != "空结果" else []


class Progress(unittest.TestCase):
    def test_three_background_paths_stop_repeating_the_same_evidence(self):
        for name, run in [
            ("discovery", lambda ask: plan(reader, ask)),
            ("notification", lambda ask: review(["test"], reader, ask)),
            ("material", lambda ask: recall([1], lambda *p: ask(*p)[0], reader)),
        ]:
            with self.subTest(name=name):
                inputs = []

                def stuck(prompt, data, *args):
                    inputs.append(data.get("progress_warning"))
                    self.assertLess(len(inputs), 8)
                    return dict(ids=[1], carry=str(len(inputs))), [], {}

                with self.assertRaisesRegex(ValueError, "no new history"):
                    run(stuck)
                self.assertEqual(len(inputs), 4)
                self.assertTrue(inputs[-1])

    def test_alternating_repeats_empty_searches_and_shorter_subranges(self):
        for cycle in [[dict(ids=[1]), dict(ids=[2])], [dict(query="空结果")],
                      [dict(ids=[1], position=61000), dict(ids=[1], position=62000)]]:
            data = {}
            w = HistoryWindow(reader, data)
            with self.assertRaisesRegex(ValueError, "no new history"):
                for req in cycle * 5:
                    w.fill(data, req)

    def test_rereads_are_allowed_and_progress_resets_the_warning(self):
        data = {}
        w = HistoryWindow(reader, data)
        w.fill(data, dict(ids=[1]))
        w.fill(data, dict(ids=[1]))
        self.assertTrue(data["progress_warning"])
        w.fill(data, dict(ids=[1], position=24000))
        self.assertNotIn("progress_warning", data)
        with self.assertRaisesRegex(ValueError, "outside read"):
            assert_source(reader, w.read, dict(id=1, quote="最后一页"))
        w.fill(data, dict(ids=[1], position=12000))
        w.fill(data, dict(ids=[1], position=23000))
        w.fill(data, dict(ids=[1], position=36000))
        self.assertNotIn("progress_warning", data)
        while data.get("result_next"):
            w.fill(data, data["result_next"])
        assert_source(reader, w.read, dict(id=1, quote="最后一页"))
        self.assertEqual(len(w.read[1]), 1)

    def test_no_fixed_round_cap_for_fresh_pages(self):
        data = {}
        w = HistoryWindow(reader, data)
        w.page_size = 650
        req, pages = dict(ids=[1]), 0
        while req:
            w.fill(data, req)
            req = data.get("result_next")
            pages += 1
        self.assertGreater(pages, 90)
        self.assertNotIn("progress_warning", data)
        assert_source(reader, w.read, dict(id=1, quote="最后一页"))
