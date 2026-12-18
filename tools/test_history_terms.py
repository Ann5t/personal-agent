import json
import unittest
from history_terms import aggregate, user_texts


class LocalTermsTest(unittest.TestCase):
    def test_provenance(self):
        def line(role, body):
            return json.dumps({"type": "response_item", "payload": {"role": role,
                "content": [{"type": "input_text", "text": body}]}})
        rows = [line("assistant", "hidden"), line("user", "交接内容"),
                line("user", "公开 https://example.org/x sk-dummy123")]
        self.assertEqual(list(user_texts(rows)), ["公开"])

    def test_counts_messages_without_word_order(self):
        result = aggregate(["苹果 苹果 香蕉", "香蕉 苹果", "其他"],
                           lambda s: [(w, "n") for w in s.split()])
        self.assertEqual(result["terms"], {"苹果": 2, "香蕉": 2})
        self.assertEqual(result["cooccurrence"], [["苹果","香蕉"]]*2)
