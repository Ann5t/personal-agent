import unittest
from unittest.mock import Mock

from notification_review import review


def answer(**data):
    return data, [], {}


class ReviewTests(unittest.TestCase):
    vote = dict(id=0, send=False, reason="uncertain")
    ref = dict(id=5, quote="changed")

    def test_no_history_control_and_malformed_votes(self):
        for votes in [[], [self.vote, self.vote], [dict(self.vote, send="false")]]:
            with self.assertRaises(ValueError):
                review(["item"], call=Mock(return_value=answer(votes=votes)))
        call = Mock(return_value=answer(votes=[self.vote]))
        self.assertFalse(review(["item"], call=call)["votes"][0]["send"])
        self.assertEqual(call.call_args.args[1]["evidence"], [])

    def test_scope_loss_during_review(self):
        row = dict(id=5, text="changed")
        reader = Mock(side_effect=[[row], [row], [row], []])
        call = Mock(side_effect=[answer(ids=[5]), answer(evidence=[self.ref]), answer(votes=[self.vote])])
        with self.assertRaises(ValueError):
            review(["item"], reader, call)
        self.assertTrue(all(not c.args[2] for c in call.call_args_list))

    def test_previews_are_not_evidence(self):
        reader = Mock(return_value=[dict(id=5, preview="changed")])
        with self.assertRaises(ValueError):
            review(["item"], reader, Mock(return_value=answer(evidence=[self.ref])))

    def test_no_web_and_no_freeform_history_in_vote(self):
        row = dict(id=5, text="other changed")
        call = Mock(side_effect=[answer(ids=[5]), answer(evidence=[self.ref]), answer(votes=[self.vote])])
        result = review(["item"], Mock(return_value=[row]), call)
        self.assertEqual(result["evidence_ids"], [5])
        self.assertNotIn("other", str(call.call_args.args[1]))
        with self.assertRaises(ValueError):
            review(["item"], call=Mock(return_value=({}, [{}], {})))
